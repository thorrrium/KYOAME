use std::path::PathBuf;

use pslsvt_snd::audio::{
    AudioEngine, PlayerCommand, PlayerEvent, RepeatMode, TrackSource, shuffled_queue,
    shuffled_round,
};

use super::{LOST_TOAST, Player, queue_edit};
use crate::library::{self, Command as LibraryCommand, Event as LibraryEvent, Library};

impl Player {
    pub(super) fn audio_files(&mut self, files: Vec<PathBuf>) -> Vec<PathBuf> {
        let mut accepted = Vec::new();
        let mut rejected = 0;
        for file in files {
            let supported = library::supported_audio(&file);
            match std::path::absolute(file) {
                Ok(path) if supported && path.is_file() => accepted.push(path),
                _ => rejected += 1,
            }
        }
        if rejected > 0 {
            self.notify(format!(
                "Пропущено недоступных или неподдерживаемых файлов: {rejected}"
            ));
        }
        accepted
    }

    pub(super) fn connect(&mut self) {
        let result =
            AudioEngine::with_output_device(self.state.device.as_deref()).or_else(|error| {
                if self.state.device.is_none() {
                    return Err(error);
                }
                let engine = AudioEngine::with_output_device(None)?;
                self.state.device = None;
                self.dirty = true;
                self.notify(LOST_TOAST.into());
                Ok(engine)
            });
        match result {
            Ok(engine) => {
                engine.configure_spectrum(self.state.optics.spectrum());
                self.engine = Some(engine);
                self.send(PlayerCommand::SetVolume(self.state.volume));
                self.send(PlayerCommand::SetRepeat(self.state.repeat));
                self.send(PlayerCommand::SetEqEnabled(self.state.eq_enabled));
                for (index, gain) in self.state.eq_gains.into_iter().enumerate() {
                    if gain != 0.0 {
                        self.send(PlayerCommand::SetEqBand(index, gain));
                    }
                }
                self.track_gain = 0.0;
                self.apply_track_gain(self.state.track);
                self.load_queue();
            }
            Err(error) => self.notify(format!("Выход звука недоступен: {error}")),
        }
    }

    pub(super) fn send(&mut self, command: PlayerCommand) -> bool {
        let Some(engine) = &mut self.engine else {
            return false;
        };
        match engine.command(command) {
            Ok(()) => true,
            Err(error) => {
                self.notify(error);
                false
            }
        }
    }

    pub(super) fn load_queue(&mut self) {
        let order = self.new_queue_order(self.state.track);
        if self.send_queue(order, self.state.queue_start) && !self.state.queue.is_empty() {
            self.cue(self.state.track, self.state.position, !self.playing);
        }
    }

    pub(super) fn new_queue_order(&self, track: usize) -> Vec<usize> {
        if self.state.shuffle {
            shuffled_queue(self.state.queue.len(), Some(track))
        } else {
            Vec::new()
        }
    }

    pub(super) fn send_queue(&mut self, order: Vec<usize>, start: usize) -> bool {
        let playlist = self
            .state
            .queue
            .iter()
            .cloned()
            .map(|path| TrackSource { path })
            .collect();
        if self.engine.is_some() && !self.send(PlayerCommand::LoadPlaylist(playlist)) {
            return false;
        }
        self.set_queue_order(order, start)
    }

    pub(super) fn set_queue_order(&mut self, order: Vec<usize>, start: usize) -> bool {
        if self.engine.is_some() {
            let command = if order.is_empty() {
                PlayerCommand::SetQueueStart(start)
            } else {
                PlayerCommand::SetQueueOrder(Some(order.clone()))
            };
            if !self.send(command) {
                return false;
            }
        }
        self.state.queue_start = start;
        self.shuffle_order = order;
        true
    }

    pub(super) fn toggle_shuffle(&mut self) {
        self.sync_audio();
        let enabled = !self.state.shuffle;
        let start = self.state.track;
        let order = if enabled {
            shuffled_queue(self.state.queue.len(), Some(start))
        } else {
            Vec::new()
        };
        if self.set_queue_order(order, start) {
            self.state.shuffle = enabled;
            self.shuffle_history.clear();
            if enabled && self.loaded {
                self.shuffle_history.push(self.state.track);
            }
            self.dirty = true;
            self.notify(
                if enabled {
                    "ПЕРЕМЕШИВАНИЕ · ВКЛ"
                } else {
                    "ПЕРЕМЕШИВАНИЕ · ВЫКЛ"
                }
                .into(),
            );
        }
    }

    pub(super) fn queue_index(&self, row: usize) -> usize {
        self.shuffle_order
            .get(row)
            .copied()
            .unwrap_or_else(|| (self.state.queue_start + row) % self.state.queue.len())
    }

    pub(super) fn queue_paths(&self) -> Vec<PathBuf> {
        (0..self.state.queue.len())
            .map(|row| self.state.queue[self.queue_index(row)].clone())
            .collect()
    }

    pub(super) fn cue(&mut self, track: usize, position: f64, paused: bool) {
        self.apply_track_gain(track);
        let Some(engine) = &self.engine else { return };
        if let Err(error) = engine.cue(track, position, paused) {
            self.notify(error);
            self.apply_track_gain(self.state.track);
            return;
        }
        if self.state.track != track {
            self.total = 0.0;
        }
        self.state.track = track;
        self.state.position = position;
        self.playing = !paused;
        self.loaded = false;
        self.ended = false;
        self.track_error = false;
        self.dirty = true;
    }

    pub(super) fn set_playing(&mut self, playing: bool) {
        if self.state.queue.is_empty() || self.playing == playing {
            return;
        }
        let at_end = self.ended || (self.total > 0.0 && self.state.position >= self.total);
        if playing && (at_end || !self.loaded) {
            self.cue(
                self.state.track,
                if at_end { 0.0 } else { self.state.position },
                false,
            );
        } else if self.send(if playing {
            PlayerCommand::Resume
        } else {
            PlayerCommand::Pause
        }) {
            self.playing = playing;
            if playing {
                self.record_recent();
            }
        }
    }

    pub(super) fn step(&mut self, offset: isize) {
        if self.state.shuffle {
            if offset < 0 {
                if self.shuffle_history.len() > 1 {
                    self.shuffle_history.pop();
                    if let Some(&track) = self.shuffle_history.last() {
                        self.cue(track, 0.0, false);
                    }
                } else if let Some(track) = shuffle_prev_target(&self.shuffle_order, self.state.track)
                {
                    self.cue(track, 0.0, false);
                }
            } else if let Some(at) = self
                .shuffle_order
                .iter()
                .position(|&index| index == self.state.track)
            {
                if let Some(&track) = self.shuffle_order.get(at + 1) {
                    self.cue(track, 0.0, false);
                } else {
                    let order = shuffled_round(self.state.queue.len(), self.state.track);
                    if let Some(&track) = order.first()
                        && self.set_queue_order(order, track)
                    {
                        self.cue(track, 0.0, false);
                    }
                }
            }
            return;
        }
        if let Some(next) = manual_target(self.state.track, self.state.queue.len(), offset) {
            self.cue(next, 0.0, false);
        }
    }

    pub(super) fn previous(&mut self) {
        if self.state.position > 3.0 {
            self.seek(0.0);
        } else {
            self.step(-1);
        }
    }

    pub(super) fn cycle_repeat(&mut self) {
        let (mode, notice) = match self.state.repeat {
            RepeatMode::Off => (RepeatMode::Queue, "ПОВТОР · ВСЯ ОЧЕРЕДЬ"),
            RepeatMode::Queue => (RepeatMode::Track, "ПОВТОР · ТЕКУЩИЙ ТРЕК"),
            RepeatMode::Track => (RepeatMode::Off, "ПОВТОР · ВЫКЛЮЧЕН"),
        };
        if self.engine.is_none() || self.send(PlayerCommand::SetRepeat(mode)) {
            self.state.repeat = mode;
            self.dirty = true;
            self.notify(notice.into());
        }
    }

    pub(super) fn seek(&mut self, seconds: f64) {
        let seconds = seconds.clamp(0.0, self.total);
        if self.loaded && self.total > 0.0 && self.send(PlayerCommand::Seek(seconds)) {
            self.state.position = seconds;
            self.loaded = false;
            self.ended = false;
            self.dirty = true;
        }
    }

    pub(super) fn add_files(&mut self, files: Vec<PathBuf>) {
        let mut audio = Vec::new();
        for file in files {
            if file.is_dir() {
                self.library_command(LibraryCommand::AddFolder(file));
            } else if library::is_playlist(&file) {
                self.library_command(LibraryCommand::ImportPlaylist(file));
            } else {
                audio.push(file);
            }
        }
        let files = self.audio_files(audio);
        if files.is_empty() {
            return;
        }
        if self.state.queue.is_empty() {
            self.playing = true;
        }
        self.layout.track_info.add(&files);
        self.library_command(LibraryCommand::ImportFiles(files.clone()));
        self.edit_queue(queue_edit::Edit::Append(files));
        self.notify("ПРИЁМ · ФАЙЛЫ ДОБАВЛЕНЫ".into());
        self.dirty = true;
    }

    pub(super) fn sync_audio(&mut self) {
        let Some(engine) = &mut self.engine else {
            return;
        };
        let (events, (position, total)) = engine.events_and_position();
        let mut skipped = false;
        for event in events {
            match event {
                PlayerEvent::SegmentStart {
                    track, total_sec, ..
                } => {
                    if self.state.shuffle && self.shuffle_history.last() != Some(&track) {
                        if self.shuffle_history.len() == 1024 {
                            self.shuffle_history.remove(0);
                        }
                        self.shuffle_history.push(track);
                    }
                    self.state.track = track;
                    self.total = total_sec;
                    self.loaded = true;
                    self.dirty = true;
                    self.apply_track_gain(track);
                    self.record_recent();
                }
                PlayerEvent::EndOfQueue => {
                    self.set_playing(false);
                    self.ended = true;
                    self.recent_track = None;
                    if !skipped {
                        self.notify("ОЧЕРЕДЬ · КОНЕЦ".into());
                    }
                }
                PlayerEvent::TrackSkipped { track, error } => {
                    skipped = true;
                    self.notify(format!("ПРОПУЩЕН ТРЕК №{} · {error}", track + 1));
                }
                PlayerEvent::TrackError(error) => {
                    self.loaded = false;
                    self.playing = false;
                    self.total = 0.0;
                    self.track_error = true;
                    self.recent_track = None;
                    self.notify(error);
                }
                PlayerEvent::DeviceLost(_) => {
                    self.playing = false;
                    self.state.device = None;
                    self.dirty = true;
                    self.notify(LOST_TOAST.into());
                    self.request_devices();
                }
                PlayerEvent::DeviceChanged(_) => self.request_devices(),
                PlayerEvent::QueueOrderChanged(order)
                    if self.state.shuffle && order.len() == self.state.queue.len() =>
                {
                    self.shuffle_order = order
                }
                _ => {}
            }
        }
        if self.loaded {
            if self.state.position != position {
                self.state.position = position;
                if (self.state.position - self.saved_position).abs() >= 1.0 {
                    self.dirty = true;
                }
            }
            self.total = total;
        }
    }

    pub(super) fn play_catalog_queue(&mut self, queue: Vec<PathBuf>, index: usize) {
        let previous = std::mem::replace(&mut self.state.queue, queue);
        let order = self.new_queue_order(index);
        if self.send_queue(order, index) {
            self.shuffle_history.clear();
            self.total = 0.0;
            self.dirty = true;
            self.cue(index, 0.0, false);
        } else {
            self.state.queue = previous;
        }
    }

    pub(super) fn play_shuffled_queue(&mut self, queue: Vec<PathBuf>) -> bool {
        if queue.is_empty() {
            return false;
        }
        let order = shuffled_queue(queue.len(), None);
        let Some(&start) = order.first() else {
            return false;
        };
        let previous = std::mem::replace(&mut self.state.queue, queue);
        if self.send_queue(order, start) {
            self.state.shuffle = true;
            self.shuffle_history.clear();
            self.total = 0.0;
            self.dirty = true;
            self.cue(start, 0.0, false);
            true
        } else {
            self.state.queue = previous;
            false
        }
    }

    pub(super) fn next_track_index(&self) -> Option<usize> {
        let len = self.state.queue.len();
        if len == 0 {
            return None;
        }
        if self.state.repeat == RepeatMode::Track {
            return (self.state.track < len).then_some(self.state.track);
        }
        if self.state.shuffle && self.shuffle_order.len() == len {
            let at = self
                .shuffle_order
                .iter()
                .position(|&index| index == self.state.track)?;
            if let Some(&next) = self.shuffle_order.get(at + 1) {
                return Some(next);
            }
            return (self.state.repeat == RepeatMode::Queue).then(|| self.shuffle_order[0]);
        }
        if self.state.track + 1 < len {
            Some(self.state.track + 1)
        } else {
            (self.state.repeat == RepeatMode::Queue).then_some(0)
        }
    }

    pub(super) fn next_track_path(&self) -> Option<&PathBuf> {
        self.next_track_index()
            .and_then(|index| self.state.queue.get(index))
    }

    pub(super) fn library_command(&mut self, command: LibraryCommand) -> bool {
        if self
            .library
            .as_ref()
            .is_some_and(|library| library.send(command))
        {
            true
        } else {
            self.notify("БИБЛИОТЕКА · НЕДОСТУПНА".into());
            false
        }
    }

    pub(super) fn sync_library(&mut self) {
        for _ in 0..128 {
            let Some(event) = self.library.as_ref().and_then(Library::receive) else {
                break;
            };
            match event {
                LibraryEvent::Index(index) => {
                    self.catalog = index;
                    self.catalog_version = self.catalog_version.wrapping_add(1);
                }
                LibraryEvent::Progress { done, total } => self.scan_progress = Some((done, total)),
                LibraryEvent::ScanFinished => self.scan_progress = None,
                LibraryEvent::Measured(path, lufs, peak, error) => {
                    self.catalog.apply_measurement(&path, lufs, peak, error);
                }
                LibraryEvent::FavoriteChanged(path, favorite) => {
                    if favorite {
                        self.catalog.favorites.insert(path);
                    } else {
                        self.catalog.favorites.remove(&path);
                    }
                    self.catalog_version = self.catalog_version.wrapping_add(1);
                }
                LibraryEvent::Playlists(playlists) => {
                    self.catalog.playlists = playlists;
                    self.catalog_version = self.catalog_version.wrapping_add(1);
                }
                LibraryEvent::Recent(path) => {
                    self.catalog.recent.retain(|entry| entry != &path);
                    self.catalog.recent.insert(0, path);
                    self.catalog.recent.truncate(100);
                    self.catalog_version = self.catalog_version.wrapping_add(1);
                }
                LibraryEvent::Cover(path, image) => {
                    self.layout.receive_cover(path, image);
                }
                LibraryEvent::Notice(message) | LibraryEvent::Error(message) => {
                    self.notify(message)
                }
            }
        }
        self.apply_track_gain(self.state.track);
    }

    pub(super) fn apply_track_gain(&mut self, index: usize) {
        let gain = if self.state.normalize_volume {
            self.state
                .queue
                .get(index)
                .and_then(|path| self.catalog.track(path))
                .map_or(0.0, |track| track.gain(self.state.normalize_preamp))
        } else {
            0.0
        };
        if self.track_gain != gain && self.send(PlayerCommand::SetTrackGain(gain)) {
            self.track_gain = gain;
        }
    }

    pub(super) fn record_recent(&mut self) {
        if self.playing
            && let Some(path) = self.state.queue.get(self.state.track)
            && self.recent_track.as_ref() != Some(path)
        {
            let path = path.clone();
            if self.library_command(LibraryCommand::Played(path.clone())) {
                self.recent_track = Some(path);
            }
        }
    }
}

pub(super) fn manual_target(current: usize, count: usize, offset: isize) -> Option<usize> {
    if current >= count {
        return None;
    }
    Some(if offset < 0 {
        current.checked_sub(1).unwrap_or(count - 1)
    } else {
        (current + 1) % count
    })
}

pub(super) fn shuffle_prev_target(order: &[usize], current: usize) -> Option<usize> {
    if order.len() < 2 {
        return None;
    }
    let at = order.iter().position(|&index| index == current).unwrap_or(0);
    let prev = at.checked_sub(1).unwrap_or(order.len() - 1);
    order.get(prev).copied()
}
