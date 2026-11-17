use std::{
    fs::File,
    io::{BufWriter, Seek, SeekFrom, Write},
    path::Path,
};

use audioadapter::Adapter;
use rubato::{
    Async, FixedAsync, Indexing, Resampler, SincInterpolationParameters, WindowFunction,
    audioadapter_buffers::direct::InterleavedSlice,
};

use super::{Result, decoder::Source};

const CHUNK: usize = 1024;

pub(super) struct FileStream {
    source: Source,
    resampler: Option<Async<f32>>,
    input: Vec<f32>,
    input_offset: usize,
    output: Vec<f32>,
    eof: bool,
    skip_delay: usize,
    fed: u64,
    emitted: u64,
    output_rate: u32,
    pub start: f64,
}

impl FileStream {
    pub fn open(path: &Path, rate: u32) -> Result<Self> {
        let source = Source::open(path)?;
        let ratio = rate as f64 / source.rate as f64;
        let resampler = if rate == source.rate {
            None
        } else {
            Some(
                Async::<f32>::new_sinc(
                    ratio,
                    1.0,
                    &SincInterpolationParameters::new(256, WindowFunction::BlackmanHarris2),
                    CHUNK,
                    2,
                    FixedAsync::Input,
                )
                .map_err(|e| e.to_string())?,
            )
        };
        let capacity = resampler.as_ref().map_or(CHUNK, |r| r.output_frames_max());
        let skip_delay = resampler.as_ref().map_or(0, |r| r.output_delay());
        Ok(Self {
            source,
            resampler,
            input: Vec::new(),
            input_offset: 0,
            output: vec![0.0; capacity * 2],
            eof: false,
            skip_delay,
            fed: 0,
            emitted: 0,
            output_rate: rate,
            start: 0.0,
        })
    }

    pub fn total(&self) -> f64 {
        self.source.total
    }
    pub fn input_rate(&self) -> u32 {
        self.source.rate
    }

    pub fn seek(&mut self, seconds: f64) -> Result<()> {
        self.source.seek(seconds)?;
        self.start = seconds;
        self.input.clear();
        self.input_offset = 0;
        self.eof = false;
        self.fed = 0;
        self.emitted = 0;
        if let Some(r) = &mut self.resampler {
            r.reset();
            self.skip_delay = r.output_delay();
        }
        Ok(())
    }

    pub fn next(&mut self) -> Result<Option<Vec<f32>>> {
        if self.resampler.is_none() {
            return self.source.packet();
        }
        loop {
            if self.input_offset > 0 {
                self.input.drain(..self.input_offset);
                self.input_offset = 0;
            }
            while (self.input.len() - self.input_offset) / 2 < CHUNK && !self.eof {
                match self.source.packet()? {
                    Some(packet) => self.input.extend(packet),
                    None => self.eof = true,
                }
            }
            let frames = ((self.input.len() - self.input_offset) / 2).min(CHUNK);
            // Integer arithmetic avoids ceil(60000.00000000001) adding a spurious frame.
            let expected = (((self.fed + frames as u64) as u128 * self.output_rate as u128)
                .div_ceil(self.source.rate as u128)) as u64;
            if self.eof && frames == 0 && self.emitted >= expected {
                return Ok(None);
            }
            let input = InterleavedSlice::new(
                &self.input[self.input_offset..self.input_offset + frames * 2],
                2,
                frames,
            )
            .map_err(|e| e.to_string())?;
            let output_frames = self.output.len() / 2;
            let mut output = InterleavedSlice::new_mut(&mut self.output, 2, output_frames)
                .map_err(|e| e.to_string())?;
            let indexing = Indexing::new().partial_len(frames);
            let Some(resampler) = &mut self.resampler else {
                return Err("ресемплер не создан".into());
            };
            let (_, produced) = resampler
                .process_into_buffer(&input, &mut output, Some(&indexing))
                .map_err(|e| e.to_string())?;
            debug_assert_eq!(input.channels(), 2);
            self.fed += frames as u64;
            self.input_offset += frames * 2;
            if self.input_offset == self.input.len() {
                self.input.clear();
                self.input_offset = 0;
            }
            let trim = self.skip_delay.min(produced);
            self.skip_delay -= trim;
            let available = produced - trim;
            let take = if self.eof {
                available.min(expected.saturating_sub(self.emitted) as usize)
            } else {
                available
            };
            self.emitted += take as u64;
            if take > 0 {
                return Ok(Some(self.output[trim * 2..(trim + take) * 2].to_vec()));
            }
        }
    }
}

/// Offline diagnostic using exactly the decoder/resampler used by the playback worker.
pub(super) fn render_file(input: &Path, output: &Path, rate: u32, start: f64) -> Result<u64> {
    if rate == 0 || !start.is_finite() || start < 0.0 {
        return Err("неверная частота или позиция".into());
    }
    if input == output {
        return Err("исходный файл нельзя использовать как выходной".into());
    }
    let mut stream = FileStream::open(input, rate)?;
    if start > 0.0 {
        stream.seek(start)?;
    }
    // create_new prevents accidental overwriting, including aliases of the input path.
    let file = File::options()
        .write(true)
        .create_new(true)
        .open(output)
        .map_err(|e| e.to_string())?;
    let mut file = BufWriter::new(file);
    file.write_all(&[0_u8; 44]).map_err(|e| e.to_string())?;
    let mut frames = 0_u64;
    while let Some(samples) = stream.next()? {
        for sample in &samples {
            file.write_all(&sample.to_le_bytes())
                .map_err(|e| e.to_string())?;
        }
        frames += (samples.len() / 2) as u64;
    }
    let bytes = u32::try_from(frames * 8).map_err(|_| "WAV превышает 4 ГБ")?;
    let mut header = Vec::with_capacity(44);
    header.extend(b"RIFF");
    header.extend(
        bytes
            .checked_add(36)
            .ok_or("WAV превышает 4 ГБ")?
            .to_le_bytes(),
    );
    header.extend(b"WAVEfmt ");
    header.extend(16_u32.to_le_bytes());
    header.extend(3_u16.to_le_bytes());
    header.extend(2_u16.to_le_bytes());
    header.extend(rate.to_le_bytes());
    header.extend(
        rate.checked_mul(8)
            .ok_or("слишком большая частота")?
            .to_le_bytes(),
    );
    header.extend(8_u16.to_le_bytes());
    header.extend(32_u16.to_le_bytes());
    header.extend(b"data");
    header.extend(bytes.to_le_bytes());
    file.seek(SeekFrom::Start(0))
        .and_then(|_| file.write_all(&header))
        .map_err(|e| e.to_string())?;
    file.flush().map_err(|e| e.to_string())?;
    Ok(frames)
}
