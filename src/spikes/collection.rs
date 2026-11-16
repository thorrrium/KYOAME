use std::{
    error::Error,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    time::Instant,
};

use symphonia::core::{
    codecs::audio::AudioDecoderOptions,
    formats::{FormatOptions, TrackType, probe::Hint},
    io::MediaSourceStream,
    meta::MetadataOptions,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn collect(root: &Path, files: &mut Vec<PathBuf>, failures: &mut Vec<String>) {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) => {
            failures.push(format!("{}: {error}", root.display()));
            return;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                failures.push(format!("{}: {error}", root.display()));
                continue;
            }
        };
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_symlink() => {}
            Ok(kind) if kind.is_dir() => collect(&path, files, failures),
            Ok(kind) if kind.is_file() => {
                if path.extension().is_some_and(|ext| {
                    ["mp3", "m4a", "flac"]
                        .iter()
                        .any(|wanted| ext.eq_ignore_ascii_case(wanted))
                }) {
                    files.push(path);
                }
            }
            Ok(_) => {}
            Err(error) => failures.push(format!("{}: {error}", path.display())),
        }
    }
}

fn decode(path: &Path) -> Result<(u64, u32, usize)> {
    let stream = MediaSourceStream::new(Box::new(File::open(path)?), Default::default());
    let mut hint = Hint::new();
    if let Some(extension) = path.extension().and_then(|ext| ext.to_str()) {
        hint.with_extension(extension);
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
    let params = track
        .codec_params
        .as_ref()
        .and_then(|params| params.audio())
        .ok_or("нет параметров аудио")?;
    // Symphonia 0.6 moved gapless from FormatOptions to AudioDecoderOptions.
    let mut decoder = symphonia::default::get_codecs().make_audio_decoder(
        params,
        &AudioDecoderOptions::default().gapless(true).verify(true),
    )?;
    let track_id = track.id;
    let mut frames = 0_u64;
    let mut rate = 0;
    let mut channels = 0;
    let mut samples = Vec::<f32>::new();
    while let Some(packet) = format.next_packet()? {
        if packet.track_id != track_id {
            continue;
        }
        // Every packet is decoded; errors are reported, never silently skipped.
        let audio = decoder.decode(&packet)?;
        frames += audio.frames() as u64;
        rate = audio.spec().rate();
        channels = audio.spec().channels().count();
        samples.resize(audio.samples_interleaved(), 0.0);
        audio.copy_to_slice_interleaved(&mut samples);
        if samples.iter().any(|sample| !sample.is_finite()) {
            return Err("декодер вернул NaN/Infinity".into());
        }
    }
    if decoder.finalize().verify_ok == Some(false) {
        return Err("контрольная сумма аудио не совпала".into());
    }
    if frames == 0 {
        return Err("не декодировано ни одного кадра".into());
    }
    Ok((frames, rate, channels))
}

pub fn report(root: &Path) -> io::Result<bool> {
    let start = Instant::now();
    let mut files = Vec::new();
    let mut traversal_errors = Vec::new();
    collect(root, &mut files, &mut traversal_errors);
    files.sort();
    let mut report = format!(
        "# Проверка коллекции\n\nПапка: `{}`\n\nSymphonia 0.6.1; полное декодирование каждого пакета до конца в PCM f32, проверка конечности семплов, gapless включён. Звук на устройство не выводится, файлы не изменяются.\n\n",
        root.display()
    );
    let mut failed = 0;
    for path in &files {
        let result = match decode(path) {
            Ok((frames, rate, channels)) => format!(
                "OK · {frames} кадров · {rate} Гц · {channels} кан. · {:.2} с",
                frames as f64 / rate as f64
            ),
            Err(error) => {
                failed += 1;
                format!("ОШИБКА · {error}")
            }
        };
        report.push_str(&format!("- {} — {result}\n", path.display()));
        println!("{} — {result}", path.display());
    }
    for error in &traversal_errors {
        report.push_str(&format!("\nОшибка обхода: {error}\n"));
    }
    report.push_str(&format!("\nИтого: {} файлов; успешно {}; ошибки декодирования {}; ошибки обхода {}. Время {:.2} с.\n", files.len(), files.len() - failed, failed, traversal_errors.len(), start.elapsed().as_secs_f64()));
    for extension in ["mp3", "m4a", "flac"] {
        let count = files
            .iter()
            .filter(|path| {
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
            })
            .count();
        report.push_str(&format!(
            "\n{extension}: {count} файлов{}.\n",
            if count == 0 {
                " — формат на этой коллекции не проверен"
            } else {
                ""
            }
        ));
    }
    fs::create_dir_all("reports")?;
    fs::write("reports/local-collection.md", &report)?;
    print!("{report}");
    Ok(!files.is_empty() && failed == 0 && traversal_errors.is_empty())
}
