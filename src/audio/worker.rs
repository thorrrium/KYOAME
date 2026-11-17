use std::{
    path::PathBuf,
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
    engine::{PlayerCommand, PlayerEvent},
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

pub(super) struct Worker {
    pub producer: Producer<Frame>,
    pub shared: Arc<Shared>,
    pub commands: Receiver<PlayerCommand>,
    pub events: Sender<Message>,
    pub rate: u32,
    playlist: Vec<PathBuf>,
    current: Option<usize>,
    source: Option<FileStream>,
    pending: Vec<f32>,
    offset: usize,
    written: u64,
    epoch: u64,
    end_sent: bool,
}

impl Worker {
    pub fn new(
        producer: Producer<Frame>,
        shared: Arc<Shared>,
        commands: Receiver<PlayerCommand>,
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
    }

    fn announce(&self) -> Result<()> {
        if let (Some(track), Some(source)) = (self.current, &self.source) {
            self.send(
                PlayerEvent::SegmentStart {
                    at_frame: self.written,
                    track,
                    start_sec: source.start,
                    total_sec: source.total(),
                },
                true,
            )?;
        }
        Ok(())
    }

    fn play(&mut self, index: usize, reset: bool) -> Result<()> {
        if index >= self.playlist.len() {
            return Err("нет такого номера трека".into());
        }
        if reset {
            self.reset();
        }
        self.source = None;
        self.current = Some(index);
        let source = FileStream::open(&self.playlist[index], self.rate)?;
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
        self.shared.paused.store(false, Ordering::Release);
        Ok(())
    }

    fn command(&mut self, command: PlayerCommand) -> Result<bool> {
        match command {
            PlayerCommand::Shutdown => return Ok(false),
            PlayerCommand::LoadPlaylist(list) => {
                self.reset();
                self.source = None;
                self.current = None;
                self.playlist = list.into_iter().map(|s| s.path).collect();
                self.shared.paused.store(true, Ordering::Release);
                self.send(PlayerEvent::Stopped, true)?;
            }
            PlayerCommand::Play(index) => self.play(index, true)?,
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
            | PlayerCommand::SetEqBand(_, _)
            | PlayerCommand::SetEqEnabled(_)
            | PlayerCommand::SetEqPreset(_) => {
                return Err("параметры звука должны передаваться через фасад".into());
            }
        }
        Ok(true)
    }

    fn pump(&mut self) -> Result<()> {
        if self.source.is_none() || self.shared.paused.load(Ordering::Acquire) {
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
                        && index + 1 < self.playlist.len()
                    {
                        self.play(index + 1, false)?;
                        return Ok(());
                    }
                    if !self.end_sent {
                        self.shared.finished.store(true, Ordering::Release);
                        self.shared.ready.store(true, Ordering::Release);
                        self.send(PlayerEvent::EndOfQueue, true)?;
                        self.end_sent = true;
                    }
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
                    Ok(command) => match self.command(command) {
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
                    Ok(command) => match self.command(command) {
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
