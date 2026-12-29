#![cfg_attr(all(windows, feature = "desktop"), windows_subsystem = "windows")]

mod console;
mod library;
mod persist;
mod spikes;
mod ui;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    if let Some(argument) = &first {
        if argument == "--audio-check" {
            let path = args.next().ok_or("после --audio-check укажи файл")?;
            let report =
                pslsvt_snd::audio::AudioEngine::check_audio_file(std::path::Path::new(&path))?;
            std::fs::create_dir_all("reports")?;
            std::fs::write("reports/local-audio-check.md", &report)?;
            print!("{report}");
            return Ok(());
        }
        if argument == "--eq-report" {
            let report = pslsvt_snd::audio::AudioEngine::eq_report()?;
            std::fs::create_dir_all("reports")?;
            std::fs::write("reports/eq-response.md", &report)?;
            print!("{report}");
            return Ok(());
        }
        if argument == "--play" {
            console::play(args)?;
            return Ok(());
        }
        if argument == "--render" {
            console::render(args)?;
            return Ok(());
        }
        if argument == "--font-report" {
            let report = spikes::fonts::report();
            std::fs::create_dir_all("reports")?;
            std::fs::write("reports/fonts.md", &report)?;
            print!("{report}");
            return Ok(());
        }
        if argument == "--stage-5-font-report" {
            let report = spikes::fonts::stage_five_report();
            std::fs::create_dir_all("reports/stage-5")?;
            std::fs::write("reports/stage-5/fonts.md", &report)?;
            print!("{report}");
            return Ok(());
        }
        if argument == "--scan" {
            let root = args.next().ok_or("после --scan укажи папку коллекции")?;
            if !spikes::collection::report(std::path::Path::new(&root))? {
                return Err(
                    "проверка коллекции завершилась с ошибками; см. reports/local-collection.md"
                        .into(),
                );
            }
            return Ok(());
        }
        if argument != "--" && argument != "--shell" && argument.to_string_lossy().starts_with("--")
        {
            return Err(format!("неизвестный аргумент: {}", argument.to_string_lossy()).into());
        }
    }
    let shell = first
        .as_deref()
        .is_some_and(|argument| argument == "--shell");
    let files = first
        .into_iter()
        .filter(|argument| argument != "--")
        .chain(args)
        .map(std::path::PathBuf::from)
        .collect();
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/kyoame.png"))?;
    let custom_titlebar = !shell
        && persist::load()
            .map(|state| state.appearance.custom_titlebar)
            .unwrap_or(false);
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_icon(icon)
            .with_decorations(!custom_titlebar)
            .with_inner_size(if shell {
                [1160.0, 740.0]
            } else {
                [1320.0, 780.0]
            })
            .with_min_inner_size([480.0, 300.0]),
        renderer: eframe::Renderer::Wgpu,
        system_font_fallback: false,
        ..Default::default()
    };
    eframe::run_native(
        "KYŌAME",
        options,
        Box::new(move |cc| {
            if shell {
                Ok(Box::new(ui::app::Shell::new(cc)?))
            } else {
                Ok(Box::new(ui::player::Player::new(cc, files)))
            }
        }),
    )?;
    Ok(())
}
