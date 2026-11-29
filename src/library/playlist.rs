use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use super::{Result, tags};

pub(super) fn read(file: &Path) -> Result<Vec<PathBuf>> {
    let file = std::path::absolute(file)?;
    let parent = file.parent().ok_or("у плейлиста нет папки")?;
    let text = fs::read_to_string(&file)?;
    let mut tracks = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        let control = line.trim_start();
        if control.is_empty() || control.starts_with('#') || control.contains("://") {
            continue;
        }
        let path = std::path::absolute(parent.join(line))?;
        if tags::supported(&path) {
            tracks.push(path);
        }
    }
    Ok(tracks)
}

pub(super) fn write(file: &Path, paths: &[PathBuf]) -> Result<()> {
    let file = std::path::absolute(file)?;
    let parent = file.parent().ok_or("у плейлиста нет папки")?;
    let mut text = String::from("#EXTM3U\n");
    for path in paths {
        let relative = path.strip_prefix(parent).unwrap_or(path);
        let line = relative
            .to_str()
            .ok_or("имя файла нельзя записать в UTF-8")?;
        if line.contains(['\n', '\r']) {
            return Err("имя файла содержит перенос строки".into());
        }
        if line.trim_start().starts_with('#') {
            text.push_str("./");
        }
        text.push_str(line);
        text.push('\n');
    }
    // Keep existing playlists intact and publish only a complete file.
    let temporary = file.with_extension(format!("{}.playlist.tmp", std::process::id()));
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let written = output
        .write_all(text.as_bytes())
        .and_then(|_| output.sync_all());
    drop(output);
    let published = written.and_then(|_| fs::hard_link(&temporary, &file));
    let cleanup = fs::remove_file(&temporary);
    published?;
    cleanup?;
    Ok(())
}
