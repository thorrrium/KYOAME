use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::Ordering,
        mpsc::{Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::Duration,
};

use rtrb::Producer;

use super::{
    Frame, Result,
    callback::{CAPACITY, Shared},
    engine::{PlayerCommand, PlayerEvent, RepeatMode, TrackSource},
    resample::FileStream,
};

pub(super) enum Message {
    Boundary {
        at: u64,
        epoch: u64,
        event: PlayerEvent,
    },
    Immediate(PlayerEvent),
}

pub(super) enum Request {
    Command(PlayerCommand),
    Cue {
        track: usize,
        position: f64,
        paused: bool,
    },
    Snapshot(Sender<PlaybackSnapshot>),
}

pub(super) struct PlaybackSnapshot {
    pub playlist: Vec<TrackSource>,
    pub paused: bool,
    pub repeat: RepeatMode,
}

#[derive(Clone, Copy)]
struct BufferedSegment {
    at: u64,
    track: usize,
    start: f64,
}

pub(super) struct Worker {
    pub producer: Producer<Frame>,
    pub shared: Arc<Shared>,
    pub commands: Receiver<Request>,
    pub events: Sender<Message>,
    pub rate: u32,
    playlist: Vec<TrackSource>,
    current: Option<usize>,
    source: Option<FileStream>,
    pending: Vec<f32>,
    offset: usize,
    written: u64,
    epoch: u64,
    end_sent: bool,
    repeat: RepeatMode,
    segments: VecDeque<BufferedSegment>,
}

impl Worker {
    pub fn new(
        producer: Producer<Frame>,
        shared: Arc<Shared>,
        commands: Receiver<Request>,
        events: Sender<Message>,
        rate: u32,
    ) -> Self {
        Self {
            producer,
            shared,
            commands,
            events,
            rate,
            playlist: Vec::new(),
            current: None,
            source: None,
            pending: Vec::new(),
            offset: 0,
            written: 0,
            epoch: 0,
            end_sent: false,
            repeat: RepeatMode::Off,
            segments: VecDeque::new(),
        }
    }

    fn send(&self, event: PlayerEvent, boundary: bool) -> Result<()> {
        let message = if boundary {
            Message::Boundary {
                at: self.written,
                epoch: self.epoch,
                event,
            }
        } else {
            Message::Immediate(event)
        };
        self.events
            .send(message)
            .map_err(|_| "получатель событий закрыт".into())
    }

    fn reset(&mut self) {
        self.shared.ready.store(false, Ordering::Release);
        self.epoch = self.shared.epoch.fetch_add(1, Ordering::AcqRel) + 1;
        self.shared
            .discard_until
            .store(self.written, Ordering::Release);
        self.pending.clear();
        self.offset = 0;
        self.shared.finished.store(false, Ordering::Release);
        self.end_sent = false;
        self.segments.clear();
    }

    fn forget_played_segments(&mut self, read: u64) {
        while self
            .segments
            .get(1)
            .is_some_and(|segment| segment.at <= read)
        {
            self.segments.pop_front();
        }
    }

    fn set_repeat(&mut self, repeat: RepeatMode) -> Result<()> {
        if self.repeat == repeat {
            return Ok(());
        }
        self.repeat = repeat;
        let read = self.shared.read.load(Ordering::Acquire);
        self.forget_played_segments(read);
        let count = self.playlist.len();
        let incompatible = self
            .segments
            .iter()
            .zip(self.segments.iter().skip(1))
            .any(|(before, after)| repeat.after(before.track, count) != Some(after.track));
        let premature_end = self.end_sent
            && read < self.written
            && self
                .current
                .is_some_and(|index| repeat.after(index, count).is_some());
        if (incompatible || premature_end)
            && let Some(segment) = self.segments.front().copied()
        {
            // A different continuation is already queued. Rebuild from the point
            // the output reached, invalidating the old samples and boundary events.
            let position =
                segment.start + read.saturating_sub(segment.at) as f64 / f64::from(self.rate);
            let paused = self.shared.paused.load(Ordering::Acquire);
            self.open_track(segment.track, true, position, paused)?;
        }
        Ok(())
    }

    fn announce(&mut self) -> Result<()> {
        if let (Some(track), Some(source)) = (self.current, &self.source) {
            let start = source.start;
            let total = source.total();
            self.send(
                PlayerEvent::SegmentStart {
                    at_frame: self.written,
                    track,
                    start_sec: start,
                    total_sec: total,
                },
                true,
            )?;
            self.forget_played_segments(self.shared.read.load(Ordering::Acquire));
            self.segments.push_back(BufferedSegment {
                at: self.written,
                track,
                start,
            });
        }
        Ok(())
    }

    fn play(&mut self, index: usize, reset: bool) -> Result<()> {
        self.open_track(index, reset, 0.0, false)
    }

    fn open_track(&mut self, index: usize, reset: bool, position: f64, paused: bool) -> Result<()> {
        if index >= self.playlist.len() {
            return Err("нет такого номера трека".into());
        }
        if reset {
            self.reset();
        }
        self.source = None;
        self.current = Some(index);
        let mut source = FileStream::open(&self.playlist[index].path, self.rate)?;
        if position > 0.0 {
            let target = if source.total() > 0.0 {
                position.min(source.total())
            } else {
                position
            };
            source.seek(target)?;
        }
        self.send(
            PlayerEvent::SourceInfo {
                track: index,
                input_rate: source.input_rate(),
                output_rate: self.rate,
            },
            false,
        )?;
        self.source = Some(source);
        self.announce()?;
        self.shared.paused.store(paused, Ordering::Release);
        Ok(())
    }

    fn request(&mut self, request: Request) -> Result<bool> {
        match request {
            Request::Command(command) => return self.command(command),
            Request::Cue {
                track,
                position,
                paused,
            } => {
                self.open_track(track, true, position, paused)?;
            }
            Request::Snapshot(reply) => {
                let _ = reply.send(PlaybackSnapshot {
                    playlist: self.playlist.clone(),
                    paused: self.shared.paused.load(Ordering::Acquire),
                    repeat: self.repeat,
                });
            }
        }
        Ok(true)
    }

    fn command(&mut self, command: PlayerCommand) -> Result<bool> {
        match command {
            PlayerCommand::Shutdown => return Ok(false),
            PlayerCommand::LoadPlaylist(list) => {
                self.reset();
                self.source = None;
                self.current = None;
                self.playlist = list;
                self.shared.paused.store(true, Ordering::Release);
                self.send(PlayerEvent::Stopped, true)?;
            }
            PlayerCommand::Play(index) => self.play(index, true)?,
            PlayerCommand::SetRepeat(repeat) => self.set_repeat(repeat)?,
            PlayerCommand::Pause => {
                self.shared.paused.store(true, Ordering::Release);
            }
            PlayerCommand::Resume => {
                self.shared.paused.store(false, Ordering::Release);
            }
            PlayerCommand::Stop => {
                self.reset();
                self.source = None;
                self.shared.paused.store(true, Ordering::Release);
                self.send(PlayerEvent::Stopped, true)?;
            }
            PlayerCommand::Seek(seconds) => {
                if self.source.is_none() {
                    if let Some(index) = self.current {
                        self.play(index, true)?;
                    } else {
                        return Err("сначала выбери трек".into());
                    }
                }
                let total = self.source.as_ref().map_or(0.0, |s| s.total());
                let target = if total > 0.0 {
                    seconds.clamp(0.0, total)
                } else {
                    seconds.max(0.0)
                };
                self.reset();
                if let Some(source) = &mut self.source {
                    source.seek(target)?;
                }
                self.announce()?;
            }
            PlayerCommand::Next => {
                if let Some(index) = self.current {
                    self.play((index + 1).min(self.playlist.len().saturating_sub(1)), true)?;
                }
            }
            PlayerCommand::Prev => {
                if let Some(index) = self.current {
                    self.play(index.saturating_sub(1), true)?;
                }
            }
            PlayerCommand::SetVolume(_)
            | PlayerCommand::SetOutputDevice(_)
            | PlayerCommand::SetTrackGain(_)
            | PlayerCommand::SetEqBand(_, _)
            | PlayerCommand::SetEqEnabled(_)
            | PlayerCommand::SetEqPreset(_) => {
                return Err("параметры звука должны передаваться через фасад".into());
            }
        }
        Ok(true)
    }

    fn pump(&mut self) -> Result<()> {
        if self.source.is_none() || self.end_sent || self.shared.paused.load(Ordering::Acquire) {
            return Ok(());
        }
        if self.offset == self.pending.len() && self.producer.slots() > 0 {
            let Some(source) = &mut self.source else {
                return Ok(());
            };
            match source.next()? {
                Some(samples) => {
                    self.pending = samples;
                    self.offset = 0;
                }
                None => {
                    if let Some(index) = self.current
                        && let Some(next) = self.repeat.after(index, self.playlist.len())
                    {
                        if self.repeat != RepeatMode::Off
                            && self.segments.back().is_some_and(|segment| {
                                segment.at == self.written && segment.start == 0.0
                            })
                        {
                            return Err("ПОВТОР · В ТРЕКЕ НЕТ ЗВУКОВЫХ ДАННЫХ".into());
                        }
                        self.play(next, false)?;
                        return Ok(());
                    }
                    self.shared.finished.store(true, Ordering::Release);
                    self.shared.ready.store(true, Ordering::Release);
                    self.send(PlayerEvent::EndOfQueue, true)?;
                    self.end_sent = true;
                    return Ok(());
                }
            }
        }
        let frames = ((self.pending.len() - self.offset) / 2)
            .min(self.producer.slots())
            .min(1024);
        for _ in 0..frames {
            let frame = [self.pending[self.offset], self.pending[self.offset + 1]];
            self.producer
                .push(frame)
                .map_err(|_| "нарушена граница записи кольца")?;
            self.offset += 2;
            self.written += 1;
            self.shared.written.store(self.written, Ordering::Release);
        }
        if CAPACITY - self.producer.slots() >= 2048 {
            self.shared.ready.store(true, Ordering::Release);
        }
        Ok(())
    }

    fn fail(&mut self, error: String) {
        self.reset();
        self.source = None;
        self.shared.paused.store(true, Ordering::Release);
        if self.send(PlayerEvent::TrackError(error), false).is_err() {
            self.shared.shutdown.store(true, Ordering::Release);
        }
    }

    pub fn run(mut self) {
        while !self.shared.shutdown.load(Ordering::Acquire) {
            loop {
                match self.commands.try_recv() {
                    Ok(request) => match self.request(request) {
                        Ok(true) => {}
                        Ok(false) => return,
                        Err(e) => self.fail(e),
                    },
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
                }
            }
            if let Err(e) = self.pump() {
                self.fail(e);
            }
            if self.source.is_none() || self.shared.paused.load(Ordering::Acquire) || self.end_sent
            {
                match self.commands.recv_timeout(Duration::from_millis(10)) {
                    Ok(request) => match self.request(request) {
                        Ok(true) => {}
                        Ok(false) => return,
                        Err(e) => self.fail(e),
                    },
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            } else if self.producer.slots() == 0 {
                thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::tests::fixture;

    #[test]
    fn repeat_uses_the_audible_track_and_replaces_incompatible_buffered_transitions() -> Result<()>
    {
        let (producer, _consumer) = rtrb::RingBuffer::new(CAPACITY);
        let shared = Arc::new(Shared::default());
        let (_commands, rx) = std::sync::mpsc::channel();
        let (events, incoming) = std::sync::mpsc::channel();
        let mut worker = Worker::new(producer, shared.clone(), rx, events, 48_000);
        let paths = [
            fixture(48_000, 2, 0.1, 440.0)?,
            fixture(48_000, 2, 0.1, 880.0)?,
        ];
        worker.command(PlayerCommand::LoadPlaylist(
            paths.into_iter().map(|path| TrackSource { path }).collect(),
        ))?;
        worker.command(PlayerCommand::Play(0))?;
        let transitions = |worker: &mut Worker, count| -> Result<Vec<(usize, f64)>> {
            let mut segments = Vec::new();
            for _ in 0..50 {
                worker.pump()?;
                for message in incoming.try_iter() {
                    if let Message::Boundary {
                        epoch,
                        event:
                            PlayerEvent::SegmentStart {
                                track, start_sec, ..
                            },
                        ..
                    } = message
                        && epoch == worker.epoch
                    {
                        segments.push((track, start_sec));
                    }
                }
                if segments.len() == count {
                    return Ok(segments);
                }
            }
            Err(format!("не дождались переходов: {segments:?}"))
        };
        assert_eq!(transitions(&mut worker, 2)?, [(0, 0.0), (1, 0.0)]);
        shared.read.store(480, Ordering::Release);
        let epoch = worker.epoch;
        worker.command(PlayerCommand::SetRepeat(RepeatMode::Track))?;
        assert!(worker.epoch > epoch);
        let repeat = transitions(&mut worker, 2)?;
        assert_eq!(repeat, [(0, 0.01), (0, 0.0)]);

        worker.command(PlayerCommand::SetRepeat(RepeatMode::Queue))?;
        let queue = transitions(&mut worker, 3)?;
        assert_eq!(queue, [(0, 0.01), (1, 0.0), (0, 0.0)]);
        worker.command(PlayerCommand::SetRepeat(RepeatMode::Off))?;
        assert_eq!(transitions(&mut worker, 2)?, [(0, 0.01), (1, 0.0)]);
        for _ in 0..30 {
            worker.pump()?;
        }
        assert!(incoming.try_iter().any(|message| matches!(message,
            Message::Boundary { event: PlayerEvent::EndOfQueue, epoch, .. } if epoch == worker.epoch)));
        Ok(())
    }
}
