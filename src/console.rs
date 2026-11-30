use std::{
    ffi::OsString,
    io::{self, BufRead},
    path::PathBuf,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use pslsvt_snd::audio::{
    AudioEngine, EQ_FREQUENCIES, EqPreset, PlayerCommand, PlayerEvent, TrackSource,
};

fn value<T: std::str::FromStr>(arg: Option<OsString>, name: &str) -> Result<T, String> {
    let arg = arg.ok_or_else(|| format!("нет значения {name}"))?;
    let text = arg
        .to_str()
        .ok_or_else(|| format!("неверное значение {name}"))?;
    text.parse()
        .map_err(|_| format!("неверное значение {name}"))
}

pub fn render(mut args: impl Iterator<Item = OsString>) -> Result<(), String> {
    let input = PathBuf::from(args.next().ok_or("укажи исходный файл")?);
    let output = PathBuf::from(args.next().ok_or("укажи новый выходной WAV")?);
    let mut rate = 48_000;
    let mut start = 0.0;
    while let Some(arg) = args.next() {
        if arg == "--rate" {
            rate = value(args.next(), "--rate")?;
        } else if arg == "--seek" {
            start = value(args.next(), "--seek")?;
        } else {
            return Err(format!("неизвестный аргумент: {}", arg.to_string_lossy()));
        }
    }
    let frames = AudioEngine::render_file(&input, &output, rate, start)?;
    println!(
        "Готово: {} · {frames} кадров · {rate} Гц · {:.6} с",
        output.display(),
        frames as f64 / rate as f64
    );
    Ok(())
}

fn help() {
    println!(
        "Эквалайзер: eq 3 +6 — третья полоса, +6 дБ; eq — настройки; preset rock; bypass on/off.\nПресеты: flat, rock, pop, jazz, classical, bass, poslesvet.\nПолосы 1–10: 31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000 Гц."
    );
    println!(
        "Команды (после каждой нажми Enter):\n  volume 0..100 / громкость 0..100\n  seek 60 / перемотка 60 — перейти на секунду 60\n  seek +5 / seek -5 — вперёд/назад на 5 секунд\n  pause / пауза, resume / продолжить, stop / стоп\n  play 1 — включить первый файл; next / дальше; prev / назад\n  status / позиция — время и счётчики\n  wait 1000 — подождать 1000 мс (для повторяемой проверки)\n  quit / выход — завершить; help / помощь — команды"
    );
}

fn status(engine: &mut AudioEngine) {
    let (seconds, total) = engine.position();
    println!(
        "Позиция: {seconds:.3} / {total:.3} с · {:?}",
        engine.diagnostics()
    );
    let spectrum = engine.spectrum();
    println!(
        "Кадр спектра: {} · RMS {:.6} · пиков: {}",
        spectrum.sequence,
        spectrum.rms,
        spectrum.peaks.len()
    );
}

fn eq_status(engine: &AudioEngine) {
    let state = engine.eq_state();
    println!(
        "Эквалайзер: {} · целевой преамп {:.2} дБ",
        if state.enabled { "ВКЛ" } else { "BYPASS" },
        if state.enabled { state.preamp_db } else { 0.0 }
    );
    for (index, (frequency, gain)) in EQ_FREQUENCIES.iter().zip(state.gains_db).enumerate() {
        println!("  {} · {frequency:.0} Гц · {gain:+.1} дБ", index + 1);
    }
}

fn events(engine: &mut AudioEngine, last_spectrum: &mut u64) {
    for event in engine.events() {
        match event {
            PlayerEvent::TrackStarted(index) => println!("Звучит трек {}", index + 1),
            PlayerEvent::SourceInfo {
                track,
                input_rate,
                output_rate,
            } => println!("Файл {}: {input_rate} → {output_rate} Гц", track + 1),
            PlayerEvent::SegmentStart {
                at_frame,
                track,
                start_sec,
                total_sec,
            } => println!(
                "Сегмент: трек {}, начало {start_sec:.3} с, всего {total_sec:.3} с, граница {at_frame}",
                track + 1
            ),
            PlayerEvent::EndOfQueue => println!("Очередь закончилась. Для повтора: play 1"),
            PlayerEvent::TrackError(error) => eprintln!("Ошибка звука: {error}"),
            PlayerEvent::TrackSkipped { track, error } => {
                eprintln!("Пропущен трек {}: {error}", track + 1)
            }
            PlayerEvent::DeviceChanged(name) => println!("Устройство вывода: {name}"),
            PlayerEvent::DeviceLost(name) => eprintln!("Устройство пропало: {name}"),
            PlayerEvent::Stopped => println!("Остановлено"),
            PlayerEvent::QueueOrderChanged(_) => {}
        }
    }
    let frame = engine.spectrum();
    if frame.sequence != *last_spectrum {
        *last_spectrum = frame.sequence;
        if let Some(error) = frame.error {
            eprintln!("Ошибка спектра: {error}");
        }
        let glyphs = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
        let bars: String = frame
            .bands
            .iter()
            .map(|value| glyphs[(value.clamp(0.0, 1.0) * 8.0).round() as usize])
            .collect();
        println!(
            "{} |{bars}| RMS {:.6} · VU {:02}/12{}",
            if frame.live {
                "LIVE · ЧЕСТНЫЕ ДАННЫЕ"
            } else {
                "DEMO · СИНТЕЗ"
            },
            frame.rms,
            (frame.vu * 12.0).round() as usize,
            if frame.vu >= 0.75 {
                " · КРАСНАЯ ЗОНА"
            } else {
                ""
            }
        );
    }
}

fn command(engine: &mut AudioEngine, line: &str, last_spectrum: &mut u64) -> Result<bool, String> {
    let mut words = line.split_whitespace();
    let Some(name) = words.next() else {
        return Ok(true);
    };
    let argument = words.next();
    let number = || {
        let text = argument.ok_or("после команды нужно число")?;
        let number = text.parse::<f64>().map_err(|_| "неверное число")?;
        if !number.is_finite() {
            return Err("число должно быть конечным");
        }
        Ok(number)
    };
    let command = match name.to_lowercase().as_str() {
        "eq" => {
            let Some(argument) = argument else {
                eq_status(engine);
                return Ok(true);
            };
            let band = argument
                .parse::<usize>()
                .map_err(|_| "номер полосы должен быть целым от 1 до 10")?;
            let index = band
                .checked_sub(1)
                .filter(|i| *i < 10)
                .ok_or("номер полосы должен быть от 1 до 10")?;
            let gain = words
                .next()
                .ok_or("пример: eq 3 +6")?
                .parse::<f32>()
                .map_err(|_| "усиление должно быть числом от −12 до +12 дБ")?;
            if words.next().is_some() {
                return Err("пример: eq 3 +6 — без дополнительных аргументов".into());
            }
            PlayerCommand::SetEqBand(index, gain)
        }
        "preset" | "пресет" => {
            if words.next().is_some() {
                return Err("после preset нужно одно название".into());
            }
            PlayerCommand::SetEqPreset(
                EqPreset::parse(argument.ok_or("укажи название пресета")?)
                    .ok_or("пресеты: flat, rock, pop, jazz, classical, bass, poslesvet")?,
            )
        }
        "bypass" => {
            if words.next().is_some() {
                return Err("пример: bypass on или bypass off".into());
            }
            PlayerCommand::SetEqEnabled(match argument {
                Some("on") => false,
                Some("off") => true,
                _ => return Err("пример: bypass on или bypass off".into()),
            })
        }
        "volume" | "vol" | "громкость" => {
            PlayerCommand::SetVolume((number()? / 100.0) as f32)
        }
        "seek" | "перемотка" => {
            let mut seconds = number()?;
            if argument.is_some_and(|a| a.starts_with('+') || a.starts_with('-')) {
                seconds += engine.position().0;
            }
            PlayerCommand::Seek(seconds.max(0.0))
        }
        "pause" | "пауза" => PlayerCommand::Pause,
        "resume" | "продолжить" => PlayerCommand::Resume,
        "stop" | "стоп" => PlayerCommand::Stop,
        "next" | "дальше" => PlayerCommand::Next,
        "prev" | "назад" => PlayerCommand::Prev,
        "play" | "играть" => {
            let index = argument
                .unwrap_or("1")
                .parse::<usize>()
                .map_err(|_| "номер трека должен быть целым")?;
            PlayerCommand::Play(index.checked_sub(1).ok_or("номера начинаются с 1")?)
        }
        "status" | "позиция" => {
            status(engine);
            return Ok(true);
        }
        "help" | "помощь" => {
            help();
            return Ok(true);
        }
        "wait" | "ждать" => {
            let milliseconds = number()?;
            if !(0.0..=60_000.0).contains(&milliseconds) {
                return Err("ожидание должно быть 0..60000 мс".into());
            }
            let end = Instant::now() + Duration::from_secs_f64(milliseconds / 1000.0);
            while Instant::now() < end {
                events(engine, last_spectrum);
                thread::sleep(Duration::from_millis(10));
            }
            return Ok(true);
        }
        "quit" | "exit" | "выход" => return Ok(false),
        _ => return Err("неизвестная команда; введи help".into()),
    };
    let eq_changed = matches!(
        command,
        PlayerCommand::SetEqBand(..)
            | PlayerCommand::SetEqEnabled(_)
            | PlayerCommand::SetEqPreset(_)
    );
    engine.command(command)?;
    if eq_changed {
        eq_status(engine);
    }
    Ok(true)
}

pub fn play(mut args: impl Iterator<Item = OsString>) -> Result<(), String> {
    let mut playlist = Vec::new();
    let mut requested_rate = None;
    let mut volume = 0.62_f32;
    while let Some(arg) = args.next() {
        if arg == "--rate" {
            requested_rate = Some(value(args.next(), "--rate")?);
        } else if arg == "--volume" {
            volume = value::<f32>(args.next(), "--volume")? / 100.0;
        } else {
            playlist.push(TrackSource { path: arg.into() });
        }
    }
    if playlist.is_empty() {
        return Err("после --play укажи один или несколько файлов".into());
    }
    let mut engine = AudioEngine::new(requested_rate)?;
    println!(
        "Вывод: {} · {} Гц · {} кан. · {:?}",
        engine.output.device, engine.output.rate, engine.output.channels, engine.output.format
    );
    engine.command(PlayerCommand::SetVolume(volume))?;
    engine.command(PlayerCommand::LoadPlaylist(playlist))?;
    engine.command(PlayerCommand::Play(0))?;
    help();
    let (tx, rx) = mpsc::channel();
    let input = thread::Builder::new()
        .name("console-input".into())
        .spawn(move || {
            for line in io::stdin().lock().lines() {
                match line {
                    Ok(line) => {
                        let quit = line.split_whitespace().next().is_some_and(|word| {
                            matches!(word.to_lowercase().as_str(), "quit" | "exit" | "выход")
                        });
                        if tx.send(Ok(line)).is_err() || quit {
                            return;
                        }
                    }
                    Err(error) => {
                        if tx.send(Err(error.to_string())).is_err() {
                            return;
                        }
                        break;
                    }
                }
            }
        })
        .map_err(|e| e.to_string())?;
    let mut last_spectrum = 0;
    loop {
        events(&mut engine, &mut last_spectrum);
        match rx.recv_timeout(Duration::from_millis(5)) {
            Ok(Ok(line)) => match command(&mut engine, &line, &mut last_spectrum) {
                Ok(true) => {}
                Ok(false) => break,
                Err(error) => eprintln!("Не выполнено: {error}"),
            },
            Ok(Err(error)) => {
                eprintln!("Ошибка ввода: {error}");
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    status(&mut engine);
    engine.shutdown()?;
    input
        .join()
        .map_err(|_| "поток ввода завершился аварийно")?;
    println!("Плеер завершён");
    Ok(())
}
