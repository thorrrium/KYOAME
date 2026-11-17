mod console;
mod spikes;
mod ui;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    if let Some(argument) = args.next() {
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
        return Err("неизвестный аргумент; доступны --play <файлы>, --render <файл> <новый.wav>, --audio-check <файл>, --eq-report, --font-report и --scan <папка>".into());
    }
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1160.0, 740.0])
            .with_min_inner_size([640.0, 480.0]),
        renderer: eframe::Renderer::Wgpu,
        system_font_fallback: false,
        ..Default::default()
    };
    eframe::run_native(
        "PSLSVT // SND · СТАДИЯ 0",
        options,
        Box::new(|cc| Ok(Box::new(ui::app::Shell::new(cc)?))),
    )?;
    Ok(())
}
