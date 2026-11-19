use std::{
    collections::HashMap,
    fs::File,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
};

use symphonia::core::{
    formats::{FormatOptions, TrackType, probe::Hint},
    io::MediaSourceStream,
    meta::MetadataOptions,
};

#[derive(Default)]
pub(super) struct TrackInfo {
    durations: HashMap<PathBuf, Option<f64>>,
    pending: Vec<Receiver<(PathBuf, Option<f64>)>>,
}

impl TrackInfo {
    pub(super) fn add(&mut self, paths: &[PathBuf]) {
        let mut new_paths = Vec::new();
        for path in paths {
            if let std::collections::hash_map::Entry::Vacant(entry) =
                self.durations.entry(path.clone())
            {
                entry.insert(None);
                new_paths.push(path.clone());
            }
        }
        if new_paths.is_empty() {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        self.pending.push(receiver);
        std::thread::spawn(move || {
            for path in new_paths {
                let duration = duration(&path);
                if sender.send((path, duration)).is_err() {
                    break;
                }
            }
        });
    }

    pub(super) fn collect(&mut self) {
        self.pending.retain(|receiver| {
            loop {
                match receiver.try_recv() {
                    Ok((path, duration)) => {
                        self.durations.insert(path, duration);
                    }
                    Err(mpsc::TryRecvError::Empty) => return true,
                    Err(mpsc::TryRecvError::Disconnected) => return false,
                }
            }
        });
    }

    pub(super) fn duration(&self, path: &Path) -> Option<f64> {
        self.durations.get(path).copied().flatten()
    }
}

fn duration(path: &Path) -> Option<f64> {
    let Ok(file) = File::open(path) else {
        return None;
    };
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|ext| ext.to_str()) {
        hint.with_extension(ext);
    }
    let Ok(format) = symphonia::default::get_probe().probe(
        &hint,
        stream,
        FormatOptions::default(),
        MetadataOptions::default(),
    ) else {
        return None;
    };
    let track = format.default_track(TrackType::Audio)?;
    track
        .duration
        .zip(track.time_base)
        .and_then(|(duration, base)| base.calc_duration(duration))
        .map(|time| time.as_secs_f64())
        .or_else(|| {
            let rate = track.codec_params.as_ref()?.audio()?.sample_rate?;
            (rate > 0).then(|| track.num_frames.map(|n| n as f64 / f64::from(rate)))?
        })
}
