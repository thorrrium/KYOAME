use ebur128::{EbuR128, Mode};
use std::{
    fs::File,
    path::Path,
    thread,
    time::{Duration, Instant},
};
use symphonia::core::{
    codecs::audio::AudioDecoderOptions,
    formats::{FormatOptions, TrackType, probe::Hint},
    io::MediaSourceStream,
    meta::MetadataOptions,
};

use super::{
    Result,
    acoustics::{AcousticCollector, AcousticVector},
};

pub(super) fn measure_with_acoustics(
    path: &Path,
    cancelled: impl Fn() -> bool,
) -> Result<(Option<f64>, f64, Option<AcousticVector>)> {
    let stream = MediaSourceStream::new(Box::new(File::open(path)?), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|part| part.to_str()) {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe().probe(
        &hint,
        stream,
        FormatOptions::default(),
        MetadataOptions::default(),
    )?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or("нет звуковой дорожки")?;
    let id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or("нет параметров аудио")?;
    let mut decoder = pslsvt_snd::audio_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default().gapless(true))?;
    let mut meter = None;
    let mut collector: Option<AcousticCollector> = None;
    let mut sample_rate = 0;
    let mut samples: Vec<f32> = Vec::new();
    let mut stereo = Vec::new();
    let mut throttle = Instant::now();
    while let Some(packet) = format.next_packet()? {
        if cancelled() {
            return Err("анализ остановлен".into());
        }
        if packet.track_id != id {
            continue;
        }
        let audio = decoder.decode(&packet)?;
        let rate = audio.spec().rate();
        let channels = audio.spec().channels().count();
        if meter.is_none() {
            meter = Some(EbuR128::new(2, rate, Mode::I | Mode::SAMPLE_PEAK)?);
            collector = Some(AcousticCollector::new(rate));
            sample_rate = rate;
        }
        if rate != sample_rate || channels == 0 {
            return Err("изменился формат аудио".into());
        }
        samples.resize(audio.samples_interleaved(), 0.0);
        audio.copy_to_slice_interleaved(&mut samples);
        if samples.iter().any(|sample| !sample.is_finite()) {
            return Err("некорректные аудиоданные".into());
        }
        if let Some(col) = collector.as_mut()
            && !col.is_complete()
        {
            col.push_interleaved(&samples, channels);
        }
        let analyzer = meter.as_mut().ok_or("анализатор недоступен")?;
        if channels == 2 {
            analyzer.add_frames_f32(&samples)?;
        } else {
            // Match the player's mono duplication and first-pair output.
            stereo.clear();
            for frame in samples.chunks_exact(channels) {
                stereo.extend([frame[0], frame[usize::from(channels > 1)]]);
            }
            analyzer.add_frames_f32(&stereo)?;
        }
        if throttle.elapsed() >= Duration::from_millis(8) {
            thread::sleep(Duration::from_millis(2));
            throttle = Instant::now();
        }
    }
    let meter = meter.ok_or("нет звуковых кадров")?;
    let lufs = meter.loudness_global()?;
    let peak = meter.sample_peak(0)?.max(meter.sample_peak(1)?);
    let acoustics = collector.and_then(AcousticCollector::finish);
    Ok((lufs.is_finite().then_some(lufs), peak, acoustics))
}

#[cfg(test)]
pub(super) fn measure(path: &Path, cancelled: impl Fn() -> bool) -> Result<(Option<f64>, f64)> {
    let (lufs, peak, _) = measure_with_acoustics(path, cancelled)?;
    Ok((lufs, peak))
}
