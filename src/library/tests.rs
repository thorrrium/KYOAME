use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use super::{Command, Event, Library, Track, db, loudness, playlist};

struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("pslsvt-{name}-{}-{suffix}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("{}: {error}", self.0.display());
        }
    }
}

fn wave(path: &Path, seconds: u32, amplitude: f32) {
    let frames = 48_000 * seconds;
    let mut data = b"RIFF".to_vec();
    data.extend((36 + frames * 4).to_le_bytes());
    data.extend(b"WAVEfmt ");
    data.extend(16_u32.to_le_bytes());
    data.extend(1_u16.to_le_bytes());
    data.extend(2_u16.to_le_bytes());
    data.extend(48_000_u32.to_le_bytes());
    data.extend(192_000_u32.to_le_bytes());
    data.extend(4_u16.to_le_bytes());
    data.extend(16_u16.to_le_bytes());
    data.extend(b"data");
    data.extend((frames * 4).to_le_bytes());
    for frame in 0..frames {
        let phase = frame as f32 * std::f32::consts::TAU / 48.0;
        let sample = (phase.sin() * amplitude * f32::from(i16::MAX)) as i16;
        data.extend(sample.to_le_bytes());
        data.extend(sample.to_le_bytes());
    }
    fs::write(path, data).unwrap();
}

fn wait_index(library: &Library, ready: impl Fn(&super::Snapshot) -> bool) -> super::Snapshot {
    let deadline = Instant::now() + Duration::from_secs(40);
    while Instant::now() < deadline {
        match library.receive() {
            Some(Event::Index(index)) if ready(&index) => return *index,
            Some(Event::Error(error)) => panic!("{error}"),
            Some(_) => {}
            None => thread::sleep(Duration::from_millis(5)),
        }
    }
    panic!("library index did not arrive");
}

#[test]
fn opus_is_indexed_analyzed_and_seekable() {
    let fixture = Fixture::new("opus");
    let folder = fixture.path("music");
    fs::create_dir(&folder).unwrap();
    let input = folder.join("tone.OPUS");
    // A 3.25 s mono sine wave encoded with FFmpeg's libopus encoder.
    fs::write(&input, include_bytes!("../../tests/fixtures/tone.opus")).unwrap();

    let library = Library::open(fixture.path("library.db"), vec![]).unwrap();
    assert!(library.send(Command::AddFolder(folder)));
    let index = wait_index(&library, |index| index.track(&input).is_some());
    let track = index.track(&input).unwrap();
    assert_eq!(track.title, "Opus test tone");
    assert_eq!(track.artist.as_deref(), Some("PSLSVT test"));
    assert!((track.duration.unwrap() - 3.25).abs() < 0.02);

    let (lufs, peak) = loudness::measure(&input, || false).unwrap();
    assert!(lufs.is_some());
    assert!((0.05..0.3).contains(&peak));

    let render = |name, start| {
        pslsvt_snd::audio::AudioEngine::render_file(&input, &fixture.path(name), 48_000, start)
            .unwrap()
    };
    assert_eq!(render("full.wav", 0.0), 156_000);
    assert_eq!(render("seek.wav", 1.125), 102_000);
}

#[test]
fn folders_restore_from_index_and_track_add_remove_changes() {
    let fixture = Fixture::new("index");
    let folder = fixture.path("Музыка");
    fs::create_dir(&folder).unwrap();
    let old = folder.join("Ночной поезд.wav");
    let new = folder.join("Утренняя станция.wav");
    wave(&old, 1, 0.1);
    let database = fixture.path("library.db");
    let library = Library::open(database.clone(), vec![]).unwrap();
    assert!(library.send(Command::AddFolder(folder.clone())));
    let index = wait_index(&library, |index| index.track(&old).is_some());
    assert_eq!(index.search("ПОЕЗД"), [0]);
    assert!(library.send(Command::SetFavorite(old.clone(), true)));
    assert!(library.send(Command::Played(old.clone())));
    drop(library);

    let db = db::open(&database).unwrap();
    let played = db
        .query_row("SELECT path FROM recent", [], |row| row.get::<_, String>(0))
        .unwrap();
    assert_eq!(Path::new(&played), old);
    db.execute("UPDATE tracks SET title = 'Кешированный заголовок'", [])
        .unwrap();
    drop(db);

    let library = Library::open(database.clone(), vec![]).unwrap();
    let index = wait_index(&library, |index| index.track(&old).is_some());
    assert!(index.favorites.contains(&old));
    assert_eq!(index.track(&old).unwrap().title, "Кешированный заголовок");
    wave(&new, 1, 0.03);
    let index = wait_index(&library, |index| index.track(&new).is_some());
    assert_eq!(index.track(&old).unwrap().title, "Кешированный заголовок");
    fs::remove_file(&old).unwrap();
    let index = wait_index(&library, |index| {
        index.track(&old).is_some_and(|track| track.missing)
    });
    assert!(index.favorites.contains(&old));
    assert!(index.track(&new).is_some_and(|track| !track.missing));
    assert!(library.send(Command::RemoveFolder(folder)));
    wait_index(&library, |index| index.folders.is_empty());
    assert!(new.is_file());
}

#[test]
fn m3u_roundtrip_keeps_unicode_missing_paths_and_duplicates() {
    let fixture = Fixture::new("playlist");
    let first = fixture.path("音.wav");
    let second = fixture.path("Дождь.flac");
    let file = fixture.path("Очередь.m3u8");
    let expected = vec![first.clone(), second, first];
    playlist::write(&file, &expected).unwrap();
    assert!(playlist::write(&file, &[]).is_err());
    assert_eq!(playlist::read(&file).unwrap(), expected);
    let mut db = db::open(&fixture.path("library.db")).unwrap();
    db::save_playlist(&mut db, "Очередь", &expected).unwrap();
    let mut stmt = db
        .prepare("SELECT path FROM playlist_tracks ORDER BY position")
        .unwrap();
    let restored: Vec<_> = stmt
        .query_map([], |row| row.get::<_, String>(0).map(PathBuf::from))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(restored, expected);
}

#[test]
fn saved_queue_and_appended_tracks_keep_their_positions_after_reopening() {
    let fixture = Fixture::new("saved-queue");
    let first = fixture.path("A.wav");
    let second = fixture.path("B.flac");
    let third = fixture.path("C.mp3");
    let database = fixture.path("library.db");
    let library = Library::open(database.clone(), vec![]).unwrap();
    assert!(library.send(Command::SavePlaylist(
        "Эфир".into(),
        vec![second.clone(), first.clone(), second.clone()]
    )));
    drop(library);
    let db = db::open(&database).unwrap();
    let entries = db::playlists(&db).unwrap();
    assert_eq!(
        entries[0].tracks,
        [second.clone(), first.clone(), second.clone()]
    );
    let id = entries[0].id;
    drop(db);
    let library = Library::open(database, vec![]).unwrap();
    assert!(library.send(Command::AppendPlaylist(id, vec![third.clone()])));
    assert!(library.send(Command::RenamePlaylist(id, "Ночной эфир".into())));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(Event::Playlists(entries)) = library.receive()
            && entries
                .first()
                .is_some_and(|playlist| playlist.name == "Ночной эфир")
        {
            assert_eq!(
                entries[0].tracks,
                [second, first, entries[0].tracks[0].clone(), third]
            );
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn catalog_persists_tags_embedded_art_and_one_bit_fallback() {
    use lofty::{
        config::WriteOptions,
        picture::{MimeType, Picture, PictureType},
        tag::{Accessor, ItemKey, Tag, TagExt, TagType},
    };
    let fixture = Fixture::new("tags");
    let song = fixture.path("file.wav");
    wave(&song, 1, 0.1);
    let mut tag = Tag::new(TagType::Id3v2);
    tag.set_title("Ночная станция".into());
    tag.set_artist("Artiste".into());
    tag.set_album("Afterglow".into());
    tag.set_year(2024);
    assert!(tag.insert_text(ItemKey::ReplayGainTrackGain, "-4.25 dB".into()));
    let art = vec![
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 4,
        0, 0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 252, 255, 31, 0, 3, 3,
        2, 0, 238, 217, 219, 226, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    tag.push_picture(Picture::new_unchecked(
        PictureType::CoverFront,
        Some(MimeType::Png),
        None,
        art.clone(),
    ));
    tag.save_to_path(&song, WriteOptions::default()).unwrap();
    let db = db::open(&fixture.path("library.db")).unwrap();
    db::update_path(&db, &song, true, false).unwrap();
    let index = db::read_snapshot(&db).unwrap();
    assert_eq!(index.search("afterglow ARTISTE 2024"), [0]);
    let track = index.track(&song).unwrap();
    assert_eq!(track.title, "Ночная станция");
    assert_eq!(track.duration, Some(1.0));
    assert_eq!(track.replay_gain, Some(-4.25));
    assert!(track.embedded);
    let cached: Vec<u8> = db
        .query_row("SELECT cover FROM tracks", [], |row| row.get(0))
        .unwrap();
    assert_eq!(cached, art);
    let glyph = &index.glyphs[&track.glyph];
    assert_eq!(glyph.len(), super::covers::BYTES);
    assert!(glyph.iter().any(|&value| value != 0));
}

#[test]
fn loudness_brings_different_levels_together_and_honors_replaygain_and_peak() {
    let fixture = Fixture::new("loudness");
    let quiet = fixture.path("quiet.wav");
    let loud = fixture.path("loud.wav");
    wave(&quiet, 2, 0.08);
    wave(&loud, 2, 0.30);
    let tracks = [quiet, loud].map(|path| {
        let (lufs, peak) = loudness::measure(&path, || false).unwrap();
        Track {
            lufs,
            peak: Some(peak),
            ..Track::default()
        }
    });
    let corrected = tracks.map(|track| track.lufs.unwrap() + f64::from(track.gain(0.0)));
    assert!(
        corrected.iter().all(|lufs| (lufs + 18.0).abs() < 0.1),
        "{corrected:?}"
    );
    let recorded = Track {
        replay_gain: Some(10.0),
        replay_peak: Some(0.8),
        lufs: Some(-12.0),
        ..Track::default()
    };
    let gain = f64::from(recorded.gain(0.0));
    assert!((gain - 1.938).abs() < 0.01);
    assert!(0.8 * 10_f64.powf(gain / 20.0) <= 1.00001);
}

#[test]
#[ignore = "release acceptance benchmark creates 10,000 directory entries"]
fn release_indexes_and_searches_ten_thousand_tracks() {
    let fixture = Fixture::new("benchmark");
    let folder = fixture.path("tracks");
    fs::create_dir(&folder).unwrap();
    let source = fixture.path("constant.wav");
    wave(&source, 1, 0.1);
    let copies: Vec<_> = (0..20)
        .map(|i| {
            let copy = fixture.path(&format!("source-{i}.wav"));
            fs::copy(&source, &copy).unwrap();
            copy
        })
        .collect();
    for i in 0..10_000 {
        fs::hard_link(&copies[i / 500], folder.join(format!("Сигнал {i:04}.wav"))).unwrap();
    }
    let library = Library::open(fixture.path("library.db"), vec![]).unwrap();
    let started = Instant::now();
    assert!(library.send(Command::AddFolder(folder)));
    let index = wait_index(&library, |index| index.tracks.len() == 10_000);
    let indexing = started.elapsed();
    let started = Instant::now();
    assert_eq!(index.search("сИГНАл 0887"), [887]);
    let search = started.elapsed();
    println!("10,000 WAV: indexing {indexing:?}, search {search:?}");
    assert!(indexing < Duration::from_secs(30));
    assert!(search < Duration::from_millis(16));
}
