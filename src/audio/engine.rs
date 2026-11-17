use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc,
        atomic::Ordering,
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use super::{
    EqPreset, EqState, Result,
    callback::{CAPACITY, Output, Shared},
    worker::{Message, Worker},
};

#[derive(Debug, Clone)]
pub struct TrackSource {
    pub path: PathBuf,
}

#[derive(Debug)]
pub enum PlayerCommand {
    Play(usize),
    Pause,
    Resume,
    Stop,
    Shutdown,
    Seek(f64),
    Next,
    Prev,
    SetVolume(f32),
    SetEqBand(usize, f32),
    SetEqEnabled(bool),
    SetEqPreset(EqPreset),
    LoadPlaylist(Vec<TrackSource>),
}

#[derive(Debug, Clone)]
pub enum PlayerEvent {
    TrackStarted(usize),
    SegmentStart {
        at_frame: u64,
        track: usize,
        start_sec: f64,
        total_sec: f64,
    },
    EndOfQueue,
    TrackError(String),
    Stopped,
    SourceInfo {
        track: usize,
        input_rate: u32,
        output_rate: u32,
    },
}

#[derive(Default, Clone)]
pub struct SpectrumFrame {
    /// Forty normalized display heights after attack/gravity.
    pub bands: Vec<f32>,
    pub peaks: Vec<f32>,
    /// Linear stereo RMS after EQ/preamp, before volume and output clamp.
    pub rms: f32,
    /// Normalized VU level; red begins at 0.75.
    pub vu: f32,
    pub live: bool,
    pub sequence: u64,
    pub error: Option<String>,
}

#[derive(Debug)]
pub struct OutputInfo {
    pub device: String,
    pub rate: u32,
    pub channels: u16,
    pub format: cpal::SampleFormat,
}

#[derive(Debug, Clone, Copy)]
pub struct Diagnostics {
    pub written: u64,
    pub read: u64,
    pub discard_until: u64,
    pub discarded: u64,
    pub underrun_frames: u64,
    pub callbacks: u64,
    pub max_callback_frames: u64,
    pub max_device_latency_us: u64,
    pub clipped_samples: u64,
    pub tap_dropped_frames: u64,
}

#[derive(Clone, Copy)]
struct Segment {
    at: u64,
    track: usize,
    start: f64,
    total: f64,
    epoch: u64,
}

pub struct AudioEngine {
    spectrum: super::spectrum::Spectrum,
    stream: Option<cpal::Stream>,
    worker: Option<JoinHandle<()>>,
    commands: Sender<PlayerCommand>,
    receiver: Receiver<Message>,
    shared: Arc<Shared>,
    pub output: OutputInfo,
    boundaries: VecDeque<(u64, u64, PlayerEvent)>,
    outbox: VecDeque<PlayerEvent>,
    segment: Option<Segment>,
    last_position: (f64, f64),
    stopped: bool,
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut output: Output,
    shared: Arc<Shared>,
) -> Result<cpal::Stream>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    let callback_shared = Arc::clone(&shared);
    device
        .build_output_stream(
            config,
            move |data: &mut [T], info| {
                assert_no_alloc::assert_no_alloc(|| {
                    output.fill(data);
                    // CPAL supplies these timestamps; reading them does not query a clock.
                    let timestamp = info.timestamp();
                    let latency = timestamp
                        .playback
                        .duration_since(timestamp.callback)
                        .as_micros();
                    callback_shared
                        .max_device_latency_us
                        .fetch_max(latency.min(u64::MAX as u128) as u64, Ordering::Relaxed);
                });
            },
            move |_| {
                shared.stream_error.store(true, Ordering::Release);
            },
            Some(Duration::from_secs(3)),
        )
        .map_err(|e| e.to_string())
}

impl AudioEngine {
    pub fn check_audio_file(path: &std::path::Path) -> Result<String> {
        super::inspect::check_file(path)
    }

    /// Offline verification through the same facade, without opening an audio device.
    pub fn render_file(
        input: &std::path::Path,
        output: &std::path::Path,
        rate: u32,
        start: f64,
    ) -> Result<u64> {
        super::resample::render_file(input, output, rate, start)
    }

    pub fn new(requested_rate: Option<u32>) -> Result<Self> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or("не найдено устройство вывода звука")?;
        let mut supported = device.default_output_config().map_err(|e| e.to_string())?;
        if let Some(rate) = requested_rate
            && rate != supported.sample_rate()
        {
            supported = device
                .supported_output_configs()
                .map_err(|e| e.to_string())?
                .filter(|c| c.channels() == 2 && c.sample_format() == cpal::SampleFormat::F32)
                .find_map(|c| c.try_with_sample_rate(rate))
                .ok_or("устройство не поддерживает запрошенную частоту в стерео f32")?;
        }
        let rate = supported.sample_rate();
        let channels = supported.channels();
        if rate == 0 || channels == 0 {
            return Err("устройство вернуло пустую конфигурацию".into());
        }
        let format = supported.sample_format();
        let info = OutputInfo {
            device: device
                .description()
                .map_err(|e| e.to_string())?
                .name()
                .into(),
            rate,
            channels,
            format,
        };
        let config = supported.config();
        let shared = Arc::new(Shared::new(rate));
        let (producer, consumer) = rtrb::RingBuffer::new(CAPACITY);
        let (tap, spectrum) = super::spectrum::Spectrum::new(rate)?;
        let mut output = Output::new(consumer, Arc::clone(&shared), rate, channels as usize);
        output.attach_tap(tap);
        let stream = match format {
            cpal::SampleFormat::F32 => build::<f32>(&device, config, output, Arc::clone(&shared)),
            cpal::SampleFormat::F64 => build::<f64>(&device, config, output, Arc::clone(&shared)),
            cpal::SampleFormat::I16 => build::<i16>(&device, config, output, Arc::clone(&shared)),
            cpal::SampleFormat::U16 => build::<u16>(&device, config, output, Arc::clone(&shared)),
            cpal::SampleFormat::I32 => build::<i32>(&device, config, output, Arc::clone(&shared)),
            cpal::SampleFormat::U32 => build::<u32>(&device, config, output, Arc::clone(&shared)),
            _ => return Err(format!("формат вывода {format:?} пока не поддерживается")),
        }?;
        stream.play().map_err(|e| e.to_string())?;
        let (commands, command_rx) = mpsc::channel();
        let (event_tx, receiver) = mpsc::channel();
        let worker_state = Worker::new(producer, Arc::clone(&shared), command_rx, event_tx, rate);
        let worker = thread::Builder::new()
            .name("audio-decoder".into())
            .spawn(move || worker_state.run())
            .map_err(|e| e.to_string())?;
        Ok(Self {
            spectrum,
            stream: Some(stream),
            worker: Some(worker),
            commands,
            receiver,
            shared,
            output: info,
            boundaries: VecDeque::new(),
            outbox: VecDeque::new(),
            segment: None,
            last_position: (0.0, 0.0),
            stopped: true,
        })
    }

    pub fn command(&self, command: PlayerCommand) -> Result<()> {
        match command {
            PlayerCommand::SetEqBand(index, db) => self.shared.eq.set_band(index, db),
            PlayerCommand::SetEqEnabled(enabled) => {
                self.shared.eq.enable(enabled);
                Ok(())
            }
            PlayerCommand::SetEqPreset(preset) => {
                self.shared.eq.preset(preset);
                Ok(())
            }
            PlayerCommand::SetVolume(value) => {
                if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                    return Err("громкость должна быть от 0 до 100 %".into());
                }
                self.shared.volume.store(value.to_bits(), Ordering::Relaxed);
                Ok(())
            }
            PlayerCommand::Seek(value) if !value.is_finite() => {
                Err("позиция должна быть конечным числом".into())
            }
            command => self
                .commands
                .send(command)
                .map_err(|_| "поток декодера остановлен".into()),
        }
    }

    fn poll(&mut self) -> u64 {
        if self.shared.stream_error.swap(false, Ordering::AcqRel) {
            self.outbox.push_back(PlayerEvent::TrackError(
                "ошибка потока устройства; перезапусти плеер".into(),
            ));
        }
        while let Ok(message) = self.receiver.try_recv() {
            match message {
                Message::Immediate(event) => self.outbox.push_back(event),
                Message::Boundary { at, epoch, event } => {
                    self.boundaries.push_back((at, epoch, event))
                }
            }
        }
        let epoch = self.shared.epoch.load(Ordering::Acquire);
        let read = self.shared.read.load(Ordering::Acquire);
        while let Some((at, event_epoch, _)) = self.boundaries.front() {
            if *event_epoch != epoch {
                self.boundaries.pop_front();
                continue;
            }
            if *at > read {
                break;
            }
            let Some((at, event_epoch, event)) = self.boundaries.pop_front() else {
                break;
            };
            match &event {
                PlayerEvent::SegmentStart {
                    track,
                    start_sec,
                    total_sec,
                    ..
                } => {
                    if self
                        .segment
                        .is_none_or(|s| s.track != *track || s.epoch != event_epoch)
                    {
                        self.outbox.push_back(PlayerEvent::TrackStarted(*track));
                    }
                    self.segment = Some(Segment {
                        at,
                        track: *track,
                        start: *start_sec,
                        total: *total_sec,
                        epoch: event_epoch,
                    });
                    self.last_position = (*start_sec, *total_sec);
                    self.stopped = false;
                }
                PlayerEvent::Stopped => {
                    self.segment = None;
                    self.last_position = (0.0, self.last_position.1);
                    self.stopped = true;
                }
                _ => {}
            }
            self.outbox.push_back(event);
        }
        read
    }

    pub fn events(&mut self) -> Vec<PlayerEvent> {
        self.poll();
        self.outbox.drain(..).collect()
    }

    pub fn position(&mut self) -> (f64, f64) {
        let read = self.poll();
        if !self.stopped
            && let Some(segment) = self.segment
            && segment.epoch == self.shared.epoch.load(Ordering::Acquire)
            && read >= segment.at
        {
            let seconds = segment.start + (read - segment.at) as f64 / self.output.rate as f64;
            self.last_position = (
                if segment.total > 0.0 {
                    seconds.min(segment.total)
                } else {
                    seconds
                },
                segment.total,
            );
        }
        self.last_position
    }

    pub fn spectrum(&self) -> SpectrumFrame {
        self.spectrum.frame()
    }

    pub fn eq_state(&self) -> EqState {
        loop {
            if let Some(state) = self.shared.eq.snapshot() {
                return state;
            }
            std::thread::yield_now();
        }
    }

    pub fn eq_report() -> Result<String> {
        super::dsp::validation::report()
    }

    pub fn diagnostics(&self) -> Diagnostics {
        Diagnostics {
            written: self.shared.written.load(Ordering::Acquire),
            read: self.shared.read.load(Ordering::Acquire),
            discard_until: self.shared.discard_until.load(Ordering::Acquire),
            discarded: self.shared.discarded.load(Ordering::Relaxed),
            underrun_frames: self.shared.underruns.load(Ordering::Relaxed),
            callbacks: self.shared.callbacks.load(Ordering::Relaxed),
            max_callback_frames: self.shared.max_callback_frames.load(Ordering::Relaxed),
            max_device_latency_us: self.shared.max_device_latency_us.load(Ordering::Relaxed),
            clipped_samples: self.shared.clipped_samples.load(Ordering::Relaxed),
            tap_dropped_frames: self.spectrum.dropped(),
        }
    }

    pub fn shutdown(&mut self) -> Result<()> {
        self.shared.shutdown.store(true, Ordering::Release);
        let joined = self.worker.take().map(|worker| worker.join());
        self.stream.take();
        self.spectrum.shutdown()?;
        if joined.is_some_and(|result| result.is_err()) {
            return Err("поток декодера завершился аварийно".into());
        }
        Ok(())
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        if let Err(error) = self.shutdown() {
            eprintln!("Ошибка завершения аудио: {error}");
        }
    }
}
