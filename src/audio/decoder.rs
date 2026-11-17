use std::{fs::File, path::Path};

use symphonia::core::{
    codecs::audio::{AudioDecoder, AudioDecoderOptions},
    formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType, probe::Hint},
    io::MediaSourceStream,
    meta::MetadataOptions,
    units::{Time, TimeBase},
};

use super::Result;

pub(super) struct Source {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track: u32,
    time_base: TimeBase,
    pub rate: u32,
    channels: usize,
    pub total: f64,
    seek_target: Option<f64>,
    at_end: bool,
    samples: Vec<f32>,
}

impl Source {
    pub fn open(path: &Path) -> Result<Self> {
        let stream = MediaSourceStream::new(
            Box::new(File::open(path).map_err(|e| format!("{}: {e}", path.display()))?),
            Default::default(),
        );
        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }
        let format = symphonia::default::get_probe()
            .probe(
                &hint,
                stream,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            .map_err(|e| e.to_string())?;
        let track = format
            .default_track(TrackType::Audio)
            .ok_or("нет звуковой дорожки")?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or("нет параметров аудио")?;
        let rate = params
            .sample_rate
            .filter(|r| *r > 0)
            .ok_or("неизвестна частота файла")?;
        let channels = params
            .channels
            .as_ref()
            .map(|c| c.count())
            .filter(|c| *c > 0)
            .ok_or("неизвестно число каналов")?;
        let time_base = track.time_base.ok_or("нет шкалы времени файла")?;
        let total = track
            .duration
            .and_then(|d| time_base.calc_duration(d))
            .map(|t| t.as_secs_f64())
            .or_else(|| track.num_frames.map(|n| n as f64 / rate as f64))
            .unwrap_or(0.0);
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(params, &AudioDecoderOptions::default().gapless(true))
            .map_err(|e| e.to_string())?;
        let track_id = track.id;
        Ok(Self {
            format,
            decoder,
            track: track_id,
            time_base,
            rate,
            channels,
            total,
            seek_target: None,
            at_end: false,
            samples: Vec::new(),
        })
    }

    pub fn seek(&mut self, seconds: f64) -> Result<()> {
        self.samples.clear();
        self.at_end = self.total > 0.0 && seconds >= self.total;
        self.seek_target = Some(seconds);
        if self.at_end {
            return Ok(());
        }
        let time = Time::try_from_secs_f64(seconds).ok_or("позиция вне допустимого времени")?;
        self.format
            .seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time,
                    track_id: Some(self.track),
                },
            )
            .map_err(|e| e.to_string())?;
        self.decoder.reset();
        Ok(())
    }

    pub fn packet(&mut self) -> Result<Option<Vec<f32>>> {
        if self.at_end {
            return Ok(None);
        }
        while let Some(packet) = self.format.next_packet().map_err(|e| e.to_string())? {
            if packet.track_id != self.track {
                continue;
            }
            let audio = self.decoder.decode(&packet).map_err(|e| e.to_string())?;
            if audio.spec().rate() != self.rate || audio.spec().channels().count() != self.channels
            {
                return Err(
                    "изменение частоты или числа каналов внутри файла пока не поддерживается"
                        .into(),
                );
            }
            self.samples.resize(audio.samples_interleaved(), 0.0);
            audio.copy_to_slice_interleaved(&mut self.samples);
            if self.samples.iter().any(|s| !s.is_finite()) {
                return Err("декодер вернул NaN/Infinity".into());
            }
            let mut skip = 0;
            if let Some(target) = self.seek_target {
                let packet_time = self
                    .time_base
                    .calc_time(packet.pts)
                    .ok_or("неверная метка времени пакета")?
                    .as_secs_f64();
                skip = ((target - packet_time).max(0.0) * self.rate as f64).round() as usize;
                if skip >= audio.frames() {
                    continue;
                }
                self.seek_target = None;
            }
            let mut stereo = Vec::with_capacity((audio.frames() - skip) * 2);
            for frame in self.samples.chunks_exact(self.channels).skip(skip) {
                stereo.push(frame[0]);
                stereo.push(if self.channels == 1 {
                    frame[0]
                } else {
                    frame[1]
                });
            }
            if !stereo.is_empty() {
                return Ok(Some(stereo));
            }
        }
        self.at_end = true;
        Ok(None)
    }
}
