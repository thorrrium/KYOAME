use std::{fs::Metadata, path::Path, time::UNIX_EPOCH};

use lofty::{
    file::{AudioFile, TaggedFileExt},
    picture::PictureType,
    probe::Probe,
    tag::{Accessor, ItemKey},
};

use super::{Result, Track, title_from_path};

pub fn supported(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "mp3" | "wav" | "ogg" | "oga" | "opus" | "flac" | "m4a" | "aac" | "alac" | "mp4"
            )
        })
}

pub(super) fn stamp(meta: &Metadata) -> Result<String> {
    let modified = meta.modified()?;
    let delta = match modified.duration_since(UNIX_EPOCH) {
        Ok(delta) => delta.as_nanos() as i128,
        Err(error) => -(error.duration().as_nanos() as i128),
    };
    Ok(format!("{}:{delta}", meta.len()))
}

fn number(text: &str) -> Option<f64> {
    text.trim()
        .trim_end_matches("dB")
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
}

pub(super) fn read(path: &Path) -> Result<(Track, Option<Vec<u8>>)> {
    let file = Probe::open(path)?.guess_file_type()?.read()?;
    let tags = || file.primary_tag().into_iter().chain(file.tags().iter());
    let title = tags()
        .find_map(|tag| {
            tag.title()
                .filter(|v| !v.trim().is_empty())
                .map(|v| v.into_owned())
        })
        .unwrap_or_else(|| title_from_path(path).into_owned());
    let artist = tags().find_map(|tag| tag.artist().map(|v| v.into_owned()));
    let album = tags().find_map(|tag| tag.album().map(|v| v.into_owned()));
    let genre = tags().find_map(|tag| {
        tag.genre()
            .or_else(|| tag.get_string(&ItemKey::Genre).map(std::borrow::Cow::Borrowed))
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    });
    let year = tags().find_map(Accessor::year);
    let track_number = tags().find_map(Accessor::track);
    let tag_number = |key| tags().find_map(|tag| tag.get_string(&key).and_then(number));
    let pictures = || tags().flat_map(|tag| tag.pictures());
    let cover = pictures()
        .find(|pic| pic.pic_type() == PictureType::CoverFront)
        .or_else(|| pictures().next())
        .map(|pic| pic.data().to_vec());
    let duration = file.properties().duration().as_secs_f64();
    let glyph = title.trim().chars().next().unwrap_or('無');
    Ok((
        Track {
            path: path.to_owned(),
            title,
            artist,
            album,
            genre,
            year,
            number: track_number,
            bitrate: file.properties().audio_bitrate(),
            duration: (duration > 0.0).then_some(duration),
            glyph: glyph.to_string(),
            embedded: cover.is_some(),
            replay_gain: tag_number(ItemKey::ReplayGainTrackGain),
            replay_peak: tag_number(ItemKey::ReplayGainTrackPeak).filter(|peak| *peak > 0.0),
            ..Track::default()
        },
        cover,
    ))
}

pub(super) fn read_genre(path: &Path) -> Option<String> {
    let file = Probe::open(path).ok()?.guess_file_type().ok()?.read().ok()?;
    let tags = || file.primary_tag().into_iter().chain(file.tags().iter());
    tags().find_map(|tag| {
        tag.genre()
            .or_else(|| tag.get_string(&ItemKey::Genre).map(std::borrow::Cow::Borrowed))
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    })
}
