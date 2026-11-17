use std::path::Path;

use super::{
    Result,
    decoder::Source,
    dsp::equalizer::{EqParameters, EqPreset, Equalizer},
    resample::FileStream,
};

#[derive(Default)]
struct Peaks {
    peak: f64,
    at: u64,
    over: u64,
}

impl Peaks {
    fn add(&mut self, sample: f64, frame: u64) {
        if sample.abs() > self.peak {
            self.peak = sample.abs();
            self.at = frame;
        }
        self.over += u64::from(sample.abs() > 1.0);
    }
}

pub(super) fn check_file(path: &Path) -> Result<String> {
    let mut source = Source::open(path)?;
    let source_rate = source.rate;
    let mut raw = Peaks::default();
    let mut frame = 0;
    while let Some(packet) = source.packet()? {
        for stereo in packet.as_chunks::<2>().0 {
            for sample in stereo {
                raw.add(*sample as f64, frame);
            }
            frame += 1;
        }
    }
    let rate = 48_000;
    let modes = [
        "FLAT",
        "BYPASS (сохранён БАСС)",
        "РОК",
        "ПОП",
        "ДЖАЗ",
        "КЛАСС",
        "БАСС",
        "ПОСЛЕСВЕТ",
        "Полоса 3 +12 дБ",
    ];
    let parameters = std::array::from_fn::<_, 9, _>(|_| EqParameters::new(rate));
    parameters[1].preset(EqPreset::Bass);
    parameters[1].enable(false);
    for (index, preset) in [
        (2, EqPreset::Rock),
        (3, EqPreset::Pop),
        (4, EqPreset::Jazz),
        (5, EqPreset::Classical),
        (6, EqPreset::Bass),
        (7, EqPreset::Poslesvet),
    ] {
        parameters[index].preset(preset);
    }
    parameters[8].set_band(2, 12.0)?;
    let mut filters = std::array::from_fn::<_, 9, _>(|_| Equalizer::new(rate));
    for (eq, settings) in filters.iter_mut().zip(&parameters) {
        for _ in 0..rate / 2 {
            eq.advance(settings);
            eq.process([0.0; 2]);
        }
        eq.clear();
    }
    let mut peaks: [Peaks; 9] = std::array::from_fn(|_| Peaks::default());
    let mut resampled = Peaks::default();
    let mut dynamic = Equalizer::new(rate);
    let mut dynamic_peak = Peaks::default();
    let mut stream = FileStream::open(path, rate)?;
    let mut frames = 0;
    let mut bypass_difference = 0.0_f64;
    while let Some(packet) = stream.next()? {
        for stereo in packet.as_chunks::<2>().0 {
            for sample in stereo {
                resampled.add(*sample as f64, frames);
            }
            for (index, eq) in filters.iter_mut().enumerate() {
                eq.advance(&parameters[index]);
                let output = eq.process(*stereo);
                for (channel, sample) in output.into_iter().enumerate() {
                    if !sample.is_finite() {
                        return Err(format!("{}: нечисловой выход", modes[index]));
                    }
                    peaks[index].add(sample, frames);
                    if index == 1 {
                        bypass_difference =
                            bypass_difference.max((sample - stereo[channel] as f64).abs());
                    }
                }
            }
            // Live preset changes every two seconds on the actual decoded music.
            dynamic.advance(&parameters[(frames / (rate as u64 * 2)) as usize % parameters.len()]);
            for sample in dynamic.process(*stereo) {
                if !sample.is_finite() {
                    return Err("нечисловой выход при смене настроек".into());
                }
                dynamic_peak.add(sample, frames);
            }
            frames += 1;
        }
    }
    let mut report = format!(
        "# Проверка хрипов на реальном треке\n\nФайл: `{}`.\n\nПроверен весь файл: {} Гц → 48000 Гц, {:.6} с. Громкость программы 100 %. Значения измерены до clamp; устройство вывода не используется.\n\n| Этап / настройка | Пик | Время пика, с | Семплов за ±1 |\n|---|---:|---:|---:|\n",
        path.file_name()
            .map_or_else(|| "файл".into(), |n| n.to_string_lossy()),
        source_rate,
        frames as f64 / rate as f64
    );
    report.push_str(&format!("| Декодер, до ресемплера | {:.9} | {:.3} | {} |\n| После ресемплера | {:.9} | {:.3} | {} |\n", raw.peak, raw.at as f64 / source_rate as f64, raw.over, resampled.peak, resampled.at as f64 / rate as f64, resampled.over));
    for (name, peak) in modes.iter().zip(&peaks) {
        report.push_str(&format!(
            "| {name} | {:.9} | {:.3} | {} |\n",
            peak.peak,
            peak.at as f64 / rate as f64,
            peak.over
        ));
    }
    report.push_str(&format!("| Переключение настроек каждые 2 с | {:.9} | {:.3} | {} |\n\nМаксимальное отличие установившегося BYPASS от входа EQ: **{bypass_difference:.12}**.\n\nЭто цифровая проверка пиков/обрезания, а не оценка слышимости и не проверка физического выхода.\n", dynamic_peak.peak, dynamic_peak.at as f64 / rate as f64, dynamic_peak.over));
    Ok(report)
}
