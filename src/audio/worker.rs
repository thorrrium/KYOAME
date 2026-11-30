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
    Immediate {
        epoch: u64,
        event: PlayerEvent,
    },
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
    pub order: Option<Vec<usize>>,
    pub queue_start: usize,
}

#[derive(Clone)]
struct BufferedSegment {
    at: u64,
    track: usize,
    start: f64,
    order: Option<Arc<[usize]>>,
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
    skipped_since_output: usize,
    repeat: RepeatMode,
    segments: VecDeque<BufferedSegment>,
    queue_start: usize,
    order: Option<Arc<[usize]>>,
    announced_order: Option<Arc<[usize]>>,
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
            skipped_since_output: 0,
            repeat: RepeatMode::Off,
            segments: VecDeque::new(),
            queue_start: 0,
            order: None,
            announced_order: None,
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
            Message::Immediate {
                epoch: self.epoch,
                event,
            }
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
        self.skipped_since_output = 0;
        self.segments.clear();
        self.announced_order = None;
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

    fn audible_track(&mut self) -> Option<usize> {
        self.forget_played_segments(self.shared.read.load(Ordering::Acquire));
        self.segments
            .front()
            .map(|segment| segment.track)
            .or(self.current)
    }

    fn set_repeat(&mut self, repeat: RepeatMode) -> Result<()> {
        if self.repeat == repeat {
            return Ok(());
        }
        self.restore_audible_order();
        self.repeat = repeat;
        self.replan_continuation()
    }

    fn restore_audible_order(&mut self) {
        self.forget_played_segments(self.shared.read.load(Ordering::Acquire));
        if let Some(segment) = self.segments.front() {
            self.order = segment.order.clone();
        }
    }

    fn set_order(&mut self, order: Option<Vec<usize>>) -> Result<()> {
        if order
            .as_ref()
            .is_some_and(|order| !super::queue_order::is_permutation(order, self.playlist.len()))
        {
            return Err("недопустимый порядок очереди".into());
        }
        self.queue_start = 0;
        self.order = order.map(Arc::from);
        self.replan_continuation()
    }

    fn replan_continuation(&mut self) -> Result<()> {
        let read = self.shared.read.load(Ordering::Acquire);
        self.forget_played_segments(read);
        let incompatible =
            self.segments
                .iter()
                .zip(self.segments.iter().skip(1))
                .any(|(before, after)| {
                    self.next_in_order(before.track) != Some(after.track)
                        || self.order.as_deref() != after.order.as_deref()
                });
        let premature_end = self.end_sent
            && read < self.written
            && self.current.is_some_and(|index| {
                self.next_in_order(index).is_some() || self.repeat == RepeatMode::Queue
            });
        if (incompatible || premature_end)
            && let Some(segment) = self.segments.front().cloned()
        {
            // A different continuation is already queued. Rebuild from the point
            // the output reached, invalidating the old samples and boundary events.
            let position =
                segment.start + read.saturating_sub(segment.at) as f64 / f64::from(self.rate);
            let paused = self.shared.paused.load(Ordering::Acquire);
            self.open_track(segment.track, true, position, paused)?;
        } else {
            for segment in &mut self.segments {
                segment.order.clone_from(&self.order);
            }
            self.announced_order.clone_from(&self.order);
        }
        Ok(())
    }

    fn next_in_order(&self, index: usize) -> Option<usize> {
        match (&self.order, self.repeat) {
            (Some(order), RepeatMode::Off | RepeatMode::Queue) => {
                let at = order.iter().position(|&item| item == index)?;
                order.get(at + 1).copied()
            }
            (None, RepeatMode::Off) => {
                let next = RepeatMode::Queue.after(index, self.playlist.len())?;
                (next != self.queue_start).then_some(next)
            }
            _ => self.repeat.after(index, self.playlist.len()),
        }
    }

    fn continuation(&mut self, index: usize) -> Option<usize> {
        let next = self.next_in_order(index);
        if next.is_none() && self.order.is_some() && self.repeat == RepeatMode::Queue {
            let order = super::queue_order::shuffled_round(self.playlist.len(), index);
            let first = order.first().copied();
            self.order = Some(order.into());
            return first;
        }
        next
    }

    fn announce(&mut self) -> Result<()> {
        if let (Some(track), Some(source)) = (self.current, &self.source) {
            let start = source.start;
            let total = source.total();
            if self.order != self.announced_order
                && let Some(order) = &self.order
            {
                self.send(PlayerEvent::QueueOrderChanged(order.to_vec()), true)?;
            }
            self.announced_order.clone_from(&self.order);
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
                order: self.order.clone(),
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
        self.start_source(index, source, paused)
    }

    fn start_source(&mut self, index: usize, source: FileStream, paused: bool) -> Result<()> {
        self.send(
            PlayerEvent::SourceInfo {
                track: index,
                input_rate: source.input_rate(),
                output_rate: self.rate,
            },
            false,
        )?;
        self.current = Some(index);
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
                self.restore_audible_order();
                self.open_track(track, true, position, paused)?;
            }
            Request::Snapshot(reply) => {
                self.forget_played_segments(self.shared.read.load(Ordering::Acquire));
                let _ = reply.send(PlaybackSnapshot {
                    playlist: self.playlist.clone(),
                    paused: self.shared.paused.load(Ordering::Acquire),
                    repeat: self.repeat,
                    queue_start: self.queue_start,
                    order: self
                        .segments
                        .front()
                        .map_or(self.order.as_deref(), |segment| segment.order.as_deref())
                        .map(<[usize]>::to_vec),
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
                self.order = None;
                self.queue_start = 0;
                self.shared.paused.store(true, Ordering::Release);
                self.send(PlayerEvent::Stopped, true)?;
            }
            PlayerCommand::Play(index) => {
                self.restore_audible_order();
                self.play(index, true)?;
            }
            PlayerCommand::SetRepeat(repeat) => self.set_repeat(repeat)?,
            PlayerCommand::SetQueueOrder(order) => self.set_order(order)?,
            PlayerCommand::SetQueueStart(start) => {
                if start > 0 && start >= self.playlist.len() {
                    return Err("недопустимое начало очереди".into());
                }
                self.queue_start = start;
                self.order = None;
                self.replan_continuation()?;
            }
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
                self.restore_audible_order();
                let index = self.audible_track().ok_or("сначала выбери трек")?;
                let paused = self.shared.paused.load(Ordering::Acquire);
                if self.current != Some(index) || self.source.is_none() {
                    self.open_track(index, true, seconds.max(0.0), paused)?;
                } else {
                    self.reset();
                    if let Some(source) = &mut self.source {
                        let total = source.total();
                        source.seek(if total > 0.0 {
                            seconds.clamp(0.0, total)
                        } else {
                            seconds.max(0.0)
                        })?;
                    }
                    self.announce()?;
                }
            }
            PlayerCommand::Next => {
                if let Some(index) = self.audible_track() {
                    self.restore_audible_order();
                    let next = self.order.as_ref().map_or_else(
                        || {
                            let next = (index + 1) % self.playlist.len();
                            if next == self.queue_start {
                                index
                            } else {
                                next
                            }
                        },
                        |order| {
                            order
                                .iter()
                                .position(|&track| track == index)
                                .and_then(|at| order.get(at + 1))
                                .copied()
                                .unwrap_or(index)
                        },
                    );
                    self.play(next, true)?;
                }
            }
            PlayerCommand::Prev => {
                if let Some(index) = self.audible_track() {
                    self.restore_audible_order();
                    let previous = self.order.as_ref().map_or_else(
                        || {
                            if index == self.queue_start {
                                index
                            } else {
                                index.checked_sub(1).unwrap_or(self.playlist.len() - 1)
                            }
                        },
                        |order| {
                            order
                                .iter()
                                .position(|&track| track == index)
                                .and_then(|at| at.checked_sub(1))
                                .and_then(|at| order.get(at))
                                .copied()
                                .unwrap_or(index)
                        },
                    );
                    self.play(previous, true)?;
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

    fn advance(&mut self, mut next: Option<usize>) -> Result<bool> {
        let count = self.playlist.len();
        while self.skipped_since_output < count {
            let Some(index) = next else {
                break;
            };
            match FileStream::open(&self.playlist[index].path, self.rate) {
                Ok(source) => {
                    self.start_source(index, source, false)?;
                    return Ok(true);
                }
                Err(error) => {
                    self.skipped_since_output += 1;
                    self.send(
                        PlayerEvent::TrackSkipped {
                            track: index,
                            error: format!("{}: {error}", self.playlist[index].path.display()),
                        },
                        true,
                    )?;
                }
            }
            next = if self.repeat == RepeatMode::Track {
                None
            } else {
                self.continuation(index)
            };
        }
        Ok(false)
    }

    fn pump(&mut self) -> Result<()> {
        if self.source.is_none() || self.end_sent || self.shared.paused.load(Ordering::Acquire) {
            return Ok(());
        }
        if self.offset == self.pending.len() && self.producer.slots() > 0 {
            let Some(source) = &mut self.source else {
                return Ok(());
            };
            let decoded = source.next();
            match decoded {
                Ok(Some(samples)) => {
                    self.pending = samples;
                    self.offset = 0;
                }
                result => {
                    if let Some(index) = self.current {
                        let error = match result {
                            Err(error) => Some(error),
                            _ if self.segments.back().is_some_and(|segment| {
                                segment.at == self.written && segment.start == 0.0
                            }) =>
                            {
                                Some("в треке нет звуковых данных".into())
                            }
                            _ => None,
                        };
                        if let Some(error) = error {
                            self.send(
                                PlayerEvent::TrackSkipped {
                                    track: index,
                                    error,
                                },
                                true,
                            )?;
                            self.skipped_since_output += 1;
                            if self.repeat == RepeatMode::Track {
                                return self.finish();
                            }
                        }
                        let next = self.continuation(index);
                        if self.advance(next)? {
                            return Ok(());
                        }
                    }
                    return self.finish();
                }
            }
        }
        let frames = ((self.pending.len() - self.offset) / 2)
            .min(self.producer.slots())
            .min(1024);
        if frames > 0 {
            self.skipped_since_output = 0;
        }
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

    fn finish(&mut self) -> Result<()> {
        self.shared.finished.store(true, Ordering::Release);
        self.shared.ready.store(true, Ordering::Release);
        self.send(PlayerEvent::EndOfQueue, true)?;
        self.end_sent = true;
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
    fn disabling_shuffle_rotates_from_the_audible_track_and_plays_once() -> Result<()> {
        let (producer, _consumer) = rtrb::RingBuffer::new(CAPACITY);
        let shared = Arc::new(Shared::default());
        let (_commands, rx) = std::sync::mpsc::channel();
        let (events, incoming) = std::sync::mpsc::channel();
        let mut worker = Worker::new(producer, shared.clone(), rx, events, 48_000);
        let path = fixture(48_000, 2, 0.1, 440.0)?;
        worker.command(PlayerCommand::LoadPlaylist(vec![TrackSource { path }; 4]))?;
        worker.command(PlayerCommand::SetQueueOrder(Some(vec![2, 1, 3, 0])))?;
        worker.command(PlayerCommand::Play(2))?;
        for _ in 0..30 {
            worker.pump()?;
        }
        assert_ne!(worker.current, Some(2));
        shared.read.store(480, Ordering::Release);
        worker.command(PlayerCommand::SetQueueStart(2))?;
        for _ in 0..60 {
            worker.pump()?;
        }
        let mut starts = Vec::new();
        let mut ended = false;
        for message in incoming.try_iter() {
            if let Message::Boundary { epoch, event, .. } = message
                && epoch == worker.epoch
            {
                match event {
                    PlayerEvent::SegmentStart {
                        track, start_sec, ..
                    } => starts.push((track, start_sec)),
                    PlayerEvent::EndOfQueue => ended = true,
                    _ => {}
                }
            }
        }
        assert_eq!(starts, [(2, 0.01), (3, 0.0), (0, 0.0), (1, 0.0)]);
        assert!(ended);
        Ok(())
    }

    #[test]
    fn shuffle_replans_the_audible_track_and_announces_the_next_round_at_its_boundary() -> Result<()>
    {
        let (producer, _consumer) = rtrb::RingBuffer::new(CAPACITY);
        let shared = Arc::new(Shared::default());
        let (_commands, rx) = std::sync::mpsc::channel();
        let (events, incoming) = std::sync::mpsc::channel();
        let mut worker = Worker::new(producer, shared.clone(), rx, events, 48_000);
        let path = fixture(48_000, 2, 0.1, 440.0)?;
        worker.command(PlayerCommand::LoadPlaylist(vec![TrackSource { path }; 4]))?;
        worker.command(PlayerCommand::Play(0))?;
        for _ in 0..30 {
            worker.pump()?;
        }
        assert_ne!(worker.current, Some(0));
        shared.read.store(480, Ordering::Release);
        worker.command(PlayerCommand::SetQueueOrder(Some(vec![0, 3, 1, 2])))?;
        assert_eq!(worker.current, Some(0));
        assert_eq!(
            worker.segments.front().map(|segment| segment.start),
            Some(0.01)
        );
        worker.command(PlayerCommand::SetRepeat(RepeatMode::Queue))?;
        for _ in 0..180 {
            worker.pump()?;
        }
        let events: Vec<_> = incoming
            .try_iter()
            .filter_map(|message| match message {
                Message::Boundary { at, epoch, event } if epoch == worker.epoch => {
                    Some((at, event))
                }
                _ => None,
            })
            .collect();
        let starts: Vec<_> = events
            .iter()
            .filter_map(|(at, event)| match event {
                PlayerEvent::SegmentStart { track, .. } => Some((*at, *track)),
                _ => None,
            })
            .collect();
        assert!(starts.len() > 4);
        assert_eq!(
            starts[..4]
                .iter()
                .map(|&(_, track)| track)
                .collect::<Vec<_>>(),
            [0, 3, 1, 2]
        );
        assert_ne!(starts[4].1, 2);
        let next_order = events
            .iter()
            .find_map(|(at, event)| match event {
                PlayerEvent::QueueOrderChanged(order) if *at == starts[4].0 => Some(order),
                _ => None,
            })
            .ok_or("no shuffle order at repeat boundary")?;
        assert_eq!(next_order.first(), Some(&starts[4].1));
        assert!(crate::audio::queue_order::is_permutation(next_order, 4));
        Ok(())
    }

    #[test]
    fn seek_and_next_use_the_playing_track_when_decoder_is_ahead() -> Result<()> {
        let (producer, _consumer) = rtrb::RingBuffer::new(CAPACITY);
        let shared = Arc::new(Shared::default());
        let (_commands, rx) = std::sync::mpsc::channel();
        let (events, _incoming) = std::sync::mpsc::channel();
        let mut worker = Worker::new(producer, shared.clone(), rx, events, 48_000);
        let path = fixture(48_000, 2, 0.1, 440.0)?;
        worker.command(PlayerCommand::LoadPlaylist(vec![TrackSource { path }; 3]))?;
        worker.command(PlayerCommand::Play(0))?;
        for _ in 0..50 {
            worker.pump()?;
        }
        assert_eq!(worker.current, Some(2));
        shared.read.store(480, Ordering::Release);
        worker.command(PlayerCommand::Next)?;
        assert_eq!(worker.current, Some(1));
        for _ in 0..50 {
            worker.pump()?;
        }
        assert_eq!(worker.current, Some(2));
        worker.command(PlayerCommand::Pause)?;
        worker.command(PlayerCommand::Seek(0.02))?;
        assert_eq!(worker.current, Some(1));
        assert_eq!(
            worker.segments.front().map(|segment| segment.start),
            Some(0.02)
        );
        assert!(shared.paused.load(Ordering::Acquire));
        Ok(())
    }

    #[test]
    fn bad_intermediate_files_do_not_discard_audio_or_stop_the_queue() -> Result<()> {
        let (producer, _consumer) = rtrb::RingBuffer::new(CAPACITY);
        let shared = Arc::new(Shared::default());
        let (_commands, rx) = std::sync::mpsc::channel();
        let (events, incoming) = std::sync::mpsc::channel();
        let mut worker = Worker::new(producer, shared, rx, events, 48_000);
        let good = fixture(48_000, 2, 0.1, 440.0)?;
        let missing = good.with_extension("missing.wav");
        let bad = good.with_extension("broken.wav");
        std::fs::write(&bad, b"broken wave").map_err(|error| error.to_string())?;
        let empty = fixture(48_000, 2, 0.0, 440.0)?;
        let paths = [good.clone(), missing, bad, empty, good];
        worker.command(PlayerCommand::LoadPlaylist(
            paths.into_iter().map(|path| TrackSource { path }).collect(),
        ))?;
        worker.command(PlayerCommand::Play(0))?;
        let epoch = worker.epoch;
        for _ in 0..100 {
            worker.pump()?;
        }
        assert_eq!(worker.epoch, epoch);
        assert_eq!(worker.written, 9_600);
        let skipped: Vec<_> = incoming
            .try_iter()
            .filter_map(|message| match message {
                Message::Boundary {
                    at: 4_800,
                    event: PlayerEvent::TrackSkipped { track, .. },
                    ..
                } => Some(track),
                _ => None,
            })
            .collect();
        assert_eq!(skipped, [1, 2, 3]);
        assert!(worker.end_sent);
        Ok(())
    }

    #[test]
    fn empty_file_and_missing_file_cannot_loop_in_repeat_mode() -> Result<()> {
        let (producer, _consumer) = rtrb::RingBuffer::new(CAPACITY);
        let shared = Arc::new(Shared::default());
        let (_commands, rx) = std::sync::mpsc::channel();
        let (events, _incoming) = std::sync::mpsc::channel();
        let mut worker = Worker::new(producer, shared, rx, events, 48_000);
        let empty = fixture(48_000, 2, 0.0, 440.0)?;
        let missing = empty.with_extension("missing.wav");
        worker.command(PlayerCommand::LoadPlaylist(
            [empty, missing]
                .into_iter()
                .map(|path| TrackSource { path })
                .collect(),
        ))?;
        for repeat in [RepeatMode::Track, RepeatMode::Queue] {
            worker.command(PlayerCommand::SetRepeat(repeat))?;
            worker.command(PlayerCommand::Play(0))?;
            for _ in 0..20 {
                worker.pump()?;
            }
            assert!(worker.end_sent);
            assert_eq!(worker.written, 0);
        }
        Ok(())
    }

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
