use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc,
        atomic::Ordering,
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use super::{
    EqPreset, EqState, Result,
    callback::{CAPACITY, Output, Shared},
    worker::{Message, Request, Worker},
};

const STREAM_INTERRUPTED: u32 = 1;
const DEVICE_UNAVAILABLE: u32 = 2;

#[derive(Debug, Clone)]
pub struct TrackSource {
    pub path: PathBuf,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub enum RepeatMode {
    #[default]
    Off,
    Queue,
    Track,
}

impl RepeatMode {
    pub(super) fn after(self, index: usize, count: usize) -> Option<usize> {
        match self {
            Self::Track => Some(index),
            _ if index + 1 < count => Some(index + 1),
            Self::Queue => Some(0),
            Self::Off => None,
        }
    }
}

#[derive(Debug)]
pub enum PlayerCommand {
    SetQueueOrder(Option<Vec<usize>>),
    SetQueueStart(usize),
    Play(usize),
    Pause,
    Resume,
    Stop,
    Shutdown,
    Seek(f64),
    Next,
    Prev,
    SetRepeat(RepeatMode),
    SetVolume(f32),
    SetOutputDevice(Option<String>),
    SetTrackGain(f32),
    SetEqBand(usize, f32),
    SetEqEnabled(bool),
    SetEqPreset(EqPreset),
    LoadPlaylist(Vec<TrackSource>),
}

#[derive(Debug, Clone)]
pub enum PlayerEvent {
    QueueOrderChanged(Vec<usize>),
    TrackStarted(usize),
    SegmentStart {
        at_frame: u64,
        track: usize,
        start_sec: f64,
        total_sec: f64,
    },
    EndOfQueue,
    TrackError(String),
    TrackSkipped {
        track: usize,
        error: String,
    },
    DeviceChanged(String),
    DeviceLost(String),
    Stopped,
    SourceInfo {
        track: usize,
        input_rate: u32,
        output_rate: u32,
    },
}

#[derive(Default, Clone)]
pub struct SpectrumFrame {
    /// Normalized display heights in ascending frequency order.
    pub bands: Vec<f32>,
    pub peaks: Vec<f32>,
    pub frequencies: Vec<f32>,
    /// Linear stereo RMS after EQ/preamp, before volume and output clamp.
    pub rms: f32,
    /// Normalized VU level; red begins at 0.75.
    pub vu: f32,
    /// Left and right normalized VU levels at the same point as `vu`.
    pub vu_stereo: [f32; 2],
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Recovery {
    Retry,
    Lost,
}

pub struct AudioEngine {
    spectrum: super::spectrum::Spectrum,
    stream: Option<cpal::Stream>,
    worker: Option<JoinHandle<()>>,
    commands: Sender<Request>,
    receiver: Receiver<Message>,
    shared: Arc<Shared>,
    pub output: OutputInfo,
    boundaries: VecDeque<(u64, u64, PlayerEvent)>,
    outbox: VecDeque<(Option<u64>, PlayerEvent)>,
    segment: Option<Segment>,
    last_position: (f64, f64),
    stopped: bool,
    ended: bool,
    requested_rate: Option<u32>,
    requested_device: Option<String>,
    device_id: cpal::DeviceId,
    next_device_check: Instant,
    recovery: Option<Recovery>,
}

fn device_name(device: &cpal::Device) -> Result<String> {
    device
        .description()
        .map(|desc| desc.name().to_owned())
        .map_err(|e| e.to_string())
}

fn output_devices(host: &cpal::Host) -> Result<impl Iterator<Item = cpal::Device>> {
    host.output_devices().map_err(|e| e.to_string())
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
            move |error| {
                let flag = if error.kind() == cpal::ErrorKind::DeviceNotAvailable {
                    DEVICE_UNAVAILABLE
                } else {
                    STREAM_INTERRUPTED
                };
                shared.stream_error.fetch_or(flag, Ordering::Release);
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
        Self::open(requested_rate, None)
    }

    pub fn with_output_device(name: Option<&str>) -> Result<Self> {
        Self::open(None, name)
    }

    pub fn devices() -> Vec<String> {
        let mut names = Vec::new();
        match output_devices(&cpal::default_host()) {
            Ok(devices) => {
                for device in devices {
                    match device_name(&device) {
                        Ok(name) => names.push(name),
                        Err(error) => eprintln!("Не удалось прочитать имя выхода: {error}"),
                    }
                }
            }
            Err(error) => eprintln!("Не удалось перечислить выходы: {error}"),
        }
        names.sort_unstable();
        names.dedup();
        names
    }

    pub fn active_output(&self) -> Option<&OutputInfo> {
        self.recovery.is_none().then_some(&self.output)
    }

    fn open(requested_rate: Option<u32>, name: Option<&str>) -> Result<Self> {
        let host = cpal::default_host();
        let device = if let Some(name) = name {
            output_devices(&host)?
                .find(|device| device_name(device).is_ok_and(|candidate| candidate == name))
                .ok_or_else(|| format!("не найден выход «{name}»"))?
        } else {
            host.default_output_device()
                .ok_or("не найдено устройство вывода звука")?
        };
        let device_id = device.id().map_err(|e| e.to_string())?;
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
            device: device_name(&device)?,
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
            ended: false,
            requested_rate,
            requested_device: name.map(str::to_owned),
            device_id,
            next_device_check: Instant::now() + Duration::from_secs(2),
            recovery: None,
        })
    }

    pub fn command(&mut self, command: PlayerCommand) -> Result<()> {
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
            PlayerCommand::SetTrackGain(db) => {
                if !db.is_finite() || !(-12.0..=12.0).contains(&db) {
                    return Err("коррекция трека должна быть от −12 до +12 дБ".into());
                }
                self.shared
                    .track_gain
                    .store(10.0_f32.powf(db / 20.0).to_bits(), Ordering::Relaxed);
                Ok(())
            }
            PlayerCommand::SetOutputDevice(name) => self.switch_output(name.as_deref()),
            PlayerCommand::Seek(value) if !value.is_finite() => {
                Err("позиция должна быть конечным числом".into())
            }
            command => self.send(Request::Command(command)),
        }
    }

    pub fn cue(&self, track: usize, position: f64, paused: bool) -> Result<()> {
        if !position.is_finite() || position < 0.0 {
            return Err("недопустимая позиция воспроизведения".into());
        }
        self.send(Request::Cue {
            track,
            position,
            paused,
        })
    }

    fn send(&self, request: Request) -> Result<()> {
        self.commands
            .send(request)
            .map_err(|_| "поток декодера остановлен".into())
    }

    fn switch_output(&mut self, name: Option<&str>) -> Result<()> {
        let mut next = Self::open(self.requested_rate, name)?;
        next.configure_spectrum(self.spectrum.settings());
        let eq = self.eq_state();
        for (index, db) in eq.gains_db.into_iter().enumerate() {
            next.shared.eq.set_band(index, db)?;
        }
        next.shared.eq.enable(eq.enabled);
        next.shared.volume.store(
            self.shared.volume.load(Ordering::Relaxed),
            Ordering::Relaxed,
        );
        next.shared.track_gain.store(
            self.shared.track_gain.load(Ordering::Relaxed),
            Ordering::Relaxed,
        );

        // Serialize with transport commands already sent to the decoder.
        let (tx, rx) = mpsc::channel();
        self.send(Request::Snapshot(tx))?;
        let snapshot = rx
            .recv_timeout(Duration::from_secs(1))
            .map_err(|e| format!("декодер не подтвердил смену выхода: {e}"))?;
        self.stream.take();
        let (position, total) = self.read_position();
        let epoch = self.shared.epoch.load(Ordering::Acquire);
        let restore = self
            .segment
            .filter(|s| s.epoch == epoch)
            .map(|s| (s.track, position, total))
            .or_else(|| {
                self.boundaries
                    .iter()
                    .find_map(|(_, pending_epoch, event)| match event {
                        PlayerEvent::SegmentStart {
                            track,
                            start_sec,
                            total_sec,
                            ..
                        } if *pending_epoch == epoch => Some((*track, *start_sec, *total_sec)),
                        _ => None,
                    })
            });
        next.command(PlayerCommand::LoadPlaylist(snapshot.playlist))?;
        next.command(match snapshot.order {
            Some(order) => PlayerCommand::SetQueueOrder(Some(order)),
            None => PlayerCommand::SetQueueStart(snapshot.queue_start),
        })?;
        next.command(PlayerCommand::SetRepeat(snapshot.repeat))?;
        if let Some((track, position, total)) = restore {
            next.cue(track, position, snapshot.paused || self.ended)?;
            next.last_position = (position, total);
        }
        next.outbox = self
            .outbox
            .drain(..)
            .filter(|(generation, event)| {
                generation.is_none()
                    || (*generation == Some(epoch) && matches!(event, PlayerEvent::EndOfQueue))
            })
            .map(|(_, event)| (None, event))
            .collect();
        next.outbox
            .push_back((None, PlayerEvent::DeviceChanged(next.output.device.clone())));
        *self = next;
        Ok(())
    }

    fn check_output(&mut self) {
        let due = Instant::now() >= self.next_device_check;
        if self.recovery.is_some() && !due {
            return;
        }
        let error = self.shared.stream_error.swap(0, Ordering::AcqRel);
        if !due && error == 0 {
            return;
        }
        self.next_device_check = Instant::now() + Duration::from_secs(2);
        let host = cpal::default_host();
        // The old endpoint can stay active when Windows chooses another default.
        let default_changed = self.requested_device.is_none()
            && host
                .default_output_device()
                .is_some_and(|device| device.id().is_ok_and(|id| id != self.device_id));
        let absent = error & DEVICE_UNAVAILABLE != 0
            || output_devices(&host).is_ok_and(|mut devices| {
                !devices.any(|device| device.id().is_ok_and(|id| id == self.device_id))
            });
        if absent && self.recovery != Some(Recovery::Lost) {
            self.requested_device = None;
            self.recovery = Some(Recovery::Lost);
            if let Err(error) = self.command(PlayerCommand::Pause) {
                eprintln!("Не удалось остановить звук при потере выхода: {error}");
            }
            self.outbox
                .push_back((None, PlayerEvent::DeviceLost(self.output.device.clone())));
        }
        if error != 0 || default_changed {
            self.recovery.get_or_insert(Recovery::Retry);
        }
        if self.recovery.is_some() {
            let target = self.requested_device.clone();
            if let Err(error) = self.switch_output(target.as_deref()) {
                eprintln!("Выход звука пока недоступен: {error}");
            }
        }
    }

    fn poll(&mut self) -> u64 {
        while let Ok(message) = self.receiver.try_recv() {
            match message {
                Message::Immediate { epoch, event } => self.outbox.push_back((Some(epoch), event)),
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
                        self.outbox
                            .push_back((Some(epoch), PlayerEvent::TrackStarted(*track)));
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
                    self.ended = false;
                }
                PlayerEvent::Stopped => {
                    self.segment = None;
                    self.last_position = (0.0, self.last_position.1);
                    self.stopped = true;
                    self.ended = false;
                }
                PlayerEvent::EndOfQueue => self.ended = true,
                _ => {}
            }
            self.outbox.push_back((Some(epoch), event));
        }
        read
    }

    pub fn events(&mut self) -> Vec<PlayerEvent> {
        self.events_and_position().0
    }

    pub fn events_and_position(&mut self) -> (Vec<PlayerEvent>, (f64, f64)) {
        self.check_output();
        let position = self.read_position();
        let epoch = self.shared.epoch.load(Ordering::Acquire);
        let events = self
            .outbox
            .drain(..)
            .filter_map(|(generation, event)| {
                generation
                    .is_none_or(|generation| generation == epoch)
                    .then_some(event)
            })
            .collect();
        (events, position)
    }

    pub fn position(&mut self) -> (f64, f64) {
        self.read_position()
    }

    fn read_position(&mut self) -> (f64, f64) {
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

    pub fn configure_spectrum(&self, settings: super::SpectrumSettings) {
        self.spectrum.configure(settings);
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
