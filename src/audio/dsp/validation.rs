use super::{
    biquad::{Biquad, Coefficients},
    equalizer::{EqParameters, EqPreset, Equalizer, FREQUENCIES},
};
use crate::audio::Result;

fn reference_db(rate: u32, frequency: f64, gains: [f32; 10]) -> f64 {
    // Independent analog peaking transfer function with bilinear prewarping.
    // This oracle does not call the production coefficient builder.
    gains
        .iter()
        .zip(FREQUENCIES)
        .map(|(gain, center)| {
            if center >= rate as f64 * 0.5 || *gain == 0.0 {
                return 0.0;
            }
            let a = 10.0_f64.powf(*gain as f64 / 40.0);
            let t = (std::f64::consts::PI * frequency / rate as f64).tan()
                / (std::f64::consts::PI * center / rate as f64).tan();
            let real = (1.0 - t * t).powi(2);
            10.0 * ((real + (a * t / 1.1).powi(2)) / (real + (t / (a * 1.1)).powi(2))).log10()
        })
        .sum()
}

fn measure(eq: &mut Equalizer, parameters: &EqParameters, rate: u32, frequency: f64) -> f64 {
    eq.clear();
    let (rotation_sin, rotation_cos) = (std::f64::consts::TAU * frequency / rate as f64).sin_cos();
    let (mut sine, mut cosine) = (0.0, 1.0);
    let settle = (rate as f64 * 0.35) as usize;
    let count = (rate as f64 * (12.0 / frequency).max(0.15)).ceil() as usize;
    let (mut ss, mut cc, mut sc, mut ys, mut yc) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for frame in 0..settle + count {
        eq.advance(parameters);
        let output = eq.process([(0.01 * sine) as f32, 0.0])[0];
        if frame >= settle {
            ss += sine * sine;
            cc += cosine * cosine;
            sc += sine * cosine;
            ys += output * sine;
            yc += output * cosine;
        }
        (sine, cosine) = (
            sine * rotation_cos + cosine * rotation_sin,
            cosine * rotation_cos - sine * rotation_sin,
        );
    }
    let determinant = ss * cc - sc * sc;
    let sine_gain = (ys * cc - yc * sc) / determinant;
    let cosine_gain = (yc * ss - ys * sc) / determinant;
    20.0 * (sine_gain.hypot(cosine_gain) / 0.01).log10()
}

fn configure(parameters: &EqParameters, gains: [f32; 10]) -> Result<()> {
    for (index, gain) in gains.into_iter().enumerate() {
        parameters.set_band(index, gain)?;
    }
    Ok(())
}

fn settle(eq: &mut Equalizer, parameters: &EqParameters, rate: u32) {
    for _ in 0..rate / 3 {
        eq.advance(parameters);
        eq.process([0.0; 2]);
    }
    eq.clear();
}

pub(super) fn response_report() -> Result<String> {
    let mut report = String::from(
        "# Офлайн-проверка эквалайзера\n\nРеальный DSP получает буфер синусов; амплитуда измеряется проекцией на sin/cos после установления фильтров. Эталон — независимая аналоговая передаточная функция с билинейным преобразованием, не коэффициенты реализации.\n\nУказанные дБ проверяются до автоматического преампа; отдельно проверяется итог с преампом. Соседние полосы перекрываются: при включении нескольких полос ожидается их суммарная АЧХ, а не число одного фейдера.\n\n| Проверка | Частота устройства | Синусов | Максимальная ошибка, дБ |\n|---|---:|---:|---:|\n",
    );
    let mut worst = 0.0_f64;
    for rate in [44_100, 48_000, 96_000] {
        let parameters = EqParameters::new(rate);
        let mut count = 0;
        let mut error = 0.0_f64;
        for band in 0..10 {
            for gain in [-12.0, -6.0, 6.0, 12.0] {
                let mut gains = [0.0; 10];
                gains[band] = gain;
                configure(&parameters, gains)?;
                let mut eq = Equalizer::new(rate);
                settle(&mut eq, &parameters, rate);
                let preamp = parameters.snapshot().ok_or("настройки заняты")?.preamp_db;
                let measured = measure(&mut eq, &parameters, rate, FREQUENCIES[band]) - preamp;
                error = error.max((measured - gain as f64).abs());
                count += 1;
            }
        }
        worst = worst.max(error);
        report.push_str(&format!(
            "| Каждая из 10 полос, −12/−6/+6/+12 дБ в центре | {rate} | {count} | {error:.9} |\n"
        ));
    }
    let rate = 48_000;
    let mut frequencies: Vec<f64> = (0..25)
        .map(|i| 20.0 * 1000.0_f64.powf(i as f64 / 24.0))
        .collect();
    frequencies.extend(FREQUENCIES);
    frequencies.sort_by(f64::total_cmp);
    frequencies.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    for (name, gains) in [
        ("FLAT", EqPreset::Flat.gains()),
        ("РОК", EqPreset::Rock.gains()),
        ("ПОП", EqPreset::Pop.gains()),
        ("ДЖАЗ", EqPreset::Jazz.gains()),
        ("КЛАСС", EqPreset::Classical.gains()),
        ("БАСС", EqPreset::Bass.gains()),
        ("ПОСЛЕСВЕТ", EqPreset::Poslesvet.gains()),
        ("Все полосы +12 дБ", [12.0; 10]),
    ] {
        let parameters = EqParameters::new(rate);
        configure(&parameters, gains)?;
        let preamp = parameters.snapshot().ok_or("настройки заняты")?.preamp_db;
        let mut eq = Equalizer::new(rate);
        settle(&mut eq, &parameters, rate);
        let mut error = 0.0_f64;
        for frequency in &frequencies {
            let measured = measure(&mut eq, &parameters, rate, *frequency);
            error = error.max((measured - (reference_db(rate, *frequency, gains) + preamp)).abs());
        }
        worst = worst.max(error);
        report.push_str(&format!(
            "| {name}, суммарная АЧХ и преамп {preamp:.3} дБ | {rate} | {} | {error:.9} |\n",
            frequencies.len()
        ));
    }
    report.push_str(&format!(
        "\nИтоговая максимальная ошибка: **{worst:.9} дБ**; допуск ±0.5 дБ.\n"
    ));
    if worst > 0.5 || !worst.is_finite() {
        return Err(format!("АЧХ не прошла допуск: {worst} дБ"));
    }
    Ok(report)
}

pub(super) fn clipping_report() -> Result<String> {
    let rate = 48_000;
    let mut report = String::from(
        "\n## Запас от клиппинга\n\nГромкость 100 %, вход до ±1. Проверяется сигнал **до clamp**, поэтому обрезание не скрывается ограничителем.\n\n| Настройка | Преамп, дБ | Наибольший пик до clamp |\n|---|---:|---:|\n",
    );
    let mut settings = vec![
        ("БАСС".to_owned(), EqPreset::Bass.gains()),
        ("Все полосы +12 дБ".to_owned(), [12.0; 10]),
    ];
    for band in 0..10 {
        let mut gains = [0.0; 10];
        gains[band] = 12.0;
        settings.push((format!("Полоса {} +12 дБ", band + 1), gains));
    }
    for (name, gains) in settings {
        let parameters = EqParameters::new(rate);
        configure(&parameters, gains)?;
        let preamp = parameters.snapshot().ok_or("настройки заняты")?.preamp_db;
        let mut eq = Equalizer::new(rate);
        settle(&mut eq, &parameters, rate);
        let mut peak = 0.0_f64;
        for frequency in [
            20.0, 31.0, 60.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 4000.0, 8000.0, 16000.0,
        ] {
            eq.clear();
            let (sin_step, cos_step) = (std::f64::consts::TAU * frequency / rate as f64).sin_cos();
            let (mut sine, mut cosine) = (0.0, 1.0);
            for _ in 0..rate / 2 {
                eq.advance(&parameters);
                for sample in eq.process([sine as f32, -sine as f32]) {
                    peak = peak.max(sample.abs());
                }
                (sine, cosine) = (
                    sine * cos_step + cosine * sin_step,
                    cosine * cos_step - sine * sin_step,
                );
            }
        }
        // A reversed, sign-matched impulse response challenges the true peak gain for bounded input.
        let mut raw = std::array::from_fn::<_, 10, _>(|i| {
            Biquad::new(Coefficients::peaking(
                rate as f64,
                FREQUENCIES[i],
                gains[i] as f64,
            ))
        });
        let mut impulse = Vec::with_capacity(rate as usize);
        for n in 0..rate {
            let mut x = if n == 0 { 1.0 } else { 0.0 };
            for filter in &mut raw {
                x = filter.sample(0, x);
            }
            impulse.push(x);
        }
        eq.clear();
        for x in impulse.iter().rev() {
            let input = if *x > 0.0 {
                1.0
            } else if *x < 0.0 {
                -1.0
            } else {
                0.0
            };
            eq.advance(&parameters);
            for sample in eq.process([input, -input]) {
                peak = peak.max(sample.abs());
            }
        }
        report.push_str(&format!("| {name} | {preamp:.3} | {peak:.8} |\n"));
        if !peak.is_finite() || peak > 1.0 {
            return Err(format!("{name}: клиппинг до ограничителя, пик {peak}"));
        }
    }
    report.push_str("\nПроверены полноуровневые синусы и неблагоприятный сигнал знаков перевёрнутого импульсного отклика. Это не обещание отсутствия клиппинга для повреждённых файлов со значениями за пределами ±1.\n");
    Ok(report)
}

pub(in crate::audio) fn report() -> Result<String> {
    let mut report = response_report()?;
    report.push_str(&clipping_report()?);
    Ok(report)
}
