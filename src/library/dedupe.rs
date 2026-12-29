use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use super::{Result, Snapshot, Track};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DuplicateKind {
    ExactSameFormat,
    CrossFormat,
    VariantName,
}

impl DuplicateKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::ExactSameFormat => "Точный дубль",
            Self::CrossFormat => "Разные форматы",
            Self::VariantName => "Похожее название",
        }
    }
}

#[derive(Clone, Debug)]
pub struct DuplicateItem {
    pub path: PathBuf,
    pub title: String,
    pub artist: Option<String>,
    pub format: String,
    pub bitrate: Option<u32>,
    pub size_bytes: u64,
    pub has_cover: bool,
}

#[derive(Clone, Debug)]
pub struct DuplicateGroup {
    pub kind: DuplicateKind,
    pub keep: DuplicateItem,
    pub duplicates: Vec<DuplicateItem>,
    pub reclaim_bytes: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct QuarantineEntry {
    pub original_path: PathBuf,
    pub quarantine_path: PathBuf,
    pub kept_path: PathBuf,
    pub size_bytes: u64,
    pub moved_at: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct QuarantineManifest {
    pub entries: Vec<QuarantineEntry>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct QuarantineSummary {
    pub files: usize,
    pub total_bytes: u64,
}

const VARIANT_TOKENS: &[&str] = &[
    "live",
    "acoustic",
    "piano",
    "instrumental",
    "inst",
    "remix",
    "slowed",
    "reverb",
    "nightcore",
    "cover",
    "demo",
    "feat",
    "ft",
    "vip",
    "extended",
    "orchestral",
    "karaoke",
    "8d",
    "tv",
    "short",
    "sped",
    "edit",
    "version",
    "ver",
    "orchestra",
    "symphony",
    "unplugged",
    "minus",
    "acapella",
];

const NOISE_PHRASES: &[&str] = &[
    "official music video",
    "official lyric video",
    "official video",
    "official audio",
    "lyric video",
    "music video",
    "lyrics",
    "audio",
    "remastered",
    "remaster",
    "hd",
    "hq",
    "4k",
];

pub struct QuarantineResult {
    pub moved: usize,
    pub moved_bytes: u64,
    pub replacements: Vec<(PathBuf, PathBuf)>,
}

type KeepScore = (u8, u32, bool, bool, bool, bool, u64);

fn format_rank(ext: &str) -> u8 {
    match ext {
        "flac" | "wav" | "alac" => 4,
        "opus" | "ogg" | "oga" => 3,
        "m4a" | "aac" | "mp4" => 2,
        "mp3" => 1,
        _ => 0,
    }
}

fn has_bracket_id_suffix(path: &Path) -> bool {
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let trimmed = stem.trim();
    if let Some(open) = trimmed.rfind('[')
        && trimmed.ends_with(']')
    {
        let inside = &trimmed[open + 1..trimmed.len() - 1];
        return (8..=15).contains(&inside.len())
            && inside
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    }
    false
}

fn strip_bracket_suffix(raw: &str) -> String {
    let mut s = raw.trim().to_owned();
    if let Some(open) = s.rfind('[')
        && s.ends_with(']')
    {
        let inside = &s[open + 1..s.len() - 1];
        if (8..=15).contains(&inside.len())
            && inside
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            s.truncate(open);
        }
    }
    s
}

fn normalize_text(raw: &str) -> (String, BTreeSet<String>) {
    let stripped = strip_bracket_suffix(raw).to_lowercase();
    let mut cleaned = stripped;
    for phrase in NOISE_PHRASES {
        cleaned = cleaned.replace(&format!("({phrase})"), " ");
        cleaned = cleaned.replace(&format!("[{phrase}]"), " ");
    }

    let mut base_tokens = Vec::new();
    let mut variant_tokens = BTreeSet::new();
    for raw_tok in cleaned.split(|c: char| !c.is_alphanumeric()) {
        if raw_tok.is_empty() {
            continue;
        }
        if VARIANT_TOKENS.contains(&raw_tok) {
            variant_tokens.insert(raw_tok.to_owned());
        } else {
            base_tokens.push(raw_tok);
        }
    }
    (base_tokens.join(" "), variant_tokens)
}

fn ext_lower(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn make_item(track: &Track, size_bytes: u64) -> DuplicateItem {
    DuplicateItem {
        path: track.path.clone(),
        title: track.title.clone(),
        artist: track.artist.clone(),
        format: ext_lower(&track.path),
        bitrate: track.bitrate,
        size_bytes,
        has_cover: track.embedded,
    }
}

fn duration_close(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (Some(da), Some(db)) if da > 0.0 && db > 0.0 => (da - db).abs() <= 12.0,
        _ => true,
    }
}

pub fn scan_duplicates(catalog: &Snapshot) -> Vec<DuplicateGroup> {
    let mut playlist_refs: HashSet<&Path> = HashSet::new();
    for pl in &catalog.playlists {
        for p in &pl.tracks {
            playlist_refs.insert(p.as_path());
        }
    }

    let mut buckets: HashMap<(String, String, BTreeSet<String>), Vec<&Track>> = HashMap::new();
    for track in &catalog.tracks {
        if track.missing {
            continue;
        }
        let (norm_title, mut variants) = normalize_text(&track.title);
        let stem_norm = track
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(normalize_text);
        if let Some((_, stem_vars)) = &stem_norm {
            variants.extend(stem_vars.iter().cloned());
        }

        let norm_artist = track
            .artist
            .as_deref()
            .map(|a| normalize_text(a).0)
            .unwrap_or_default();

        let (key_artist, key_title) = if norm_title.is_empty() {
            continue;
        } else if !norm_artist.is_empty() {
            (norm_artist, norm_title)
        } else if let Some((st, _)) = stem_norm
            && !st.is_empty()
        {
            (String::new(), st)
        } else {
            continue;
        };

        buckets
            .entry((key_artist, key_title, variants))
            .or_default()
            .push(track);
    }

    let mut groups = Vec::new();
    for ((_, _, _), tracks) in buckets {
        if tracks.len() < 2 {
            continue;
        }
        // Cluster by duration proximity (<= 12s difference)
        let mut clusters: Vec<Vec<&Track>> = Vec::new();
        for track in tracks {
            let mut placed = false;
            for cluster in &mut clusters {
                if cluster
                    .iter()
                    .all(|existing| duration_close(existing.duration, track.duration))
                {
                    cluster.push(track);
                    placed = true;
                    break;
                }
            }
            if !placed {
                clusters.push(vec![track]);
            }
        }

        for cluster in clusters {
            if cluster.len() < 2 {
                continue;
            }
            let mut scored: Vec<(DuplicateItem, KeepScore)> = cluster
                .into_iter()
                .map(|t| {
                    let size_bytes = fs::metadata(&t.path).map(|m| m.len()).unwrap_or(0);
                    let item = make_item(t, size_bytes);
                    let score = (
                        format_rank(&item.format),
                        item.bitrate.unwrap_or(0),
                        item.has_cover,
                        t.album.is_some() || t.genre.is_some(),
                        !has_bracket_id_suffix(&t.path),
                        catalog.favorites.contains(&t.path)
                            || playlist_refs.contains(t.path.as_path()),
                        size_bytes,
                    );
                    (item, score)
                })
                .collect();
            scored.sort_by_key(|a| std::cmp::Reverse(a.1));

            let formats: HashSet<&str> = scored.iter().map(|(i, _)| i.format.as_str()).collect();
            let raw_titles: HashSet<String> = scored
                .iter()
                .map(|(i, _)| i.title.trim().to_lowercase())
                .collect();
            let kind = if formats.len() > 1 {
                DuplicateKind::CrossFormat
            } else if raw_titles.len() == 1 {
                DuplicateKind::ExactSameFormat
            } else {
                DuplicateKind::VariantName
            };

            let mut iter = scored.into_iter().map(|(i, _)| i);
            let Some(keep) = iter.next() else {
                continue;
            };
            let duplicates: Vec<DuplicateItem> = iter.collect();
            let reclaim_bytes = duplicates.iter().map(|d| d.size_bytes).sum();
            groups.push(DuplicateGroup {
                kind,
                keep,
                duplicates,
                reclaim_bytes,
            });
        }
    }

    groups.sort_by(|a, b| {
        b.reclaim_bytes
            .cmp(&a.reclaim_bytes)
            .then_with(|| a.keep.title.to_lowercase().cmp(&b.keep.title.to_lowercase()))
    });
    groups
}

fn manifest_path(dir: &Path) -> PathBuf {
    dir.join("manifest.json")
}

fn read_manifest(dir: &Path) -> QuarantineManifest {
    let path = manifest_path(dir);
    let Ok(bytes) = fs::read(path) else {
        return QuarantineManifest::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn write_manifest(dir: &Path, manifest: &QuarantineManifest) -> Result<()> {
    fs::create_dir_all(dir)?;
    let bytes = serde_json::to_vec_pretty(manifest)?;
    fs::write(manifest_path(dir), bytes)?;
    Ok(())
}

pub fn quarantine_summary(dir: &Path) -> QuarantineSummary {
    let manifest = read_manifest(dir);
    let mut files = 0usize;
    let mut total_bytes = 0u64;
    for entry in manifest.entries {
        if entry.quarantine_path.is_file() {
            files += 1;
            total_bytes += entry.size_bytes;
        }
    }
    QuarantineSummary { files, total_bytes }
}

fn move_file_safe(src: &Path, dst: &Path) -> Result<()> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    if fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    let src_len = fs::metadata(src)?.len();
    fs::copy(src, dst)?;
    let dst_len = fs::metadata(dst)?.len();
    if dst_len != src_len {
        let _ = fs::remove_file(dst);
        return Err("не совпал размер файла при переносе в карантин".into());
    }
    fs::remove_file(src)?;
    Ok(())
}

pub fn move_to_quarantine(
    dir: &Path,
    groups: &[DuplicateGroup],
) -> Result<QuarantineResult> {
    let mut manifest = read_manifest(dir);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let batch_dir = dir.join("files").join(now.to_string());
    let mut moved = 0usize;
    let mut moved_bytes = 0u64;
    let mut replacements = Vec::new();
    let mut seq = 0usize;

    for group in groups {
        for dup in &group.duplicates {
            if !dup.path.is_file() {
                continue;
            }
            let file_name = dup
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| format!("dup_{seq}.audio"));
            let mut dest = batch_dir.join(&file_name);
            while dest.exists() {
                seq += 1;
                dest = batch_dir.join(format!("{seq}_{file_name}"));
            }
            move_file_safe(&dup.path, &dest)?;
            manifest.entries.push(QuarantineEntry {
                original_path: dup.path.clone(),
                quarantine_path: dest,
                kept_path: group.keep.path.clone(),
                size_bytes: dup.size_bytes,
                moved_at: now,
            });
            replacements.push((dup.path.clone(), group.keep.path.clone()));
            moved += 1;
            moved_bytes += dup.size_bytes;
            seq += 1;
        }
    }

    if moved > 0 {
        write_manifest(dir, &manifest)?;
    }
    Ok(QuarantineResult {
        moved,
        moved_bytes,
        replacements,
    })
}

pub fn restore_all(dir: &Path) -> Result<usize> {
    let manifest = read_manifest(dir);
    if manifest.entries.is_empty() {
        return Ok(0);
    }
    let mut remaining = Vec::new();
    let mut restored = 0usize;
    for entry in manifest.entries {
        if !entry.quarantine_path.is_file() {
            continue;
        }
        if entry.original_path.exists() {
            remaining.push(entry);
            continue;
        }
        if move_file_safe(&entry.quarantine_path, &entry.original_path).is_ok() {
            restored += 1;
        } else {
            remaining.push(entry);
        }
    }
    write_manifest(
        dir,
        &QuarantineManifest {
            entries: remaining,
        },
    )?;
    Ok(restored)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(path: &str, artist: &str, title: &str, duration: f64, bitrate: u32) -> Track {
        Track {
            path: path.into(),
            artist: Some(artist.into()),
            title: title.into(),
            duration: Some(duration),
            bitrate: Some(bitrate),
            ..Track::default()
        }
    }

    #[test]
    fn dedupe_groups_cross_format_and_keeps_higher_quality() {
        let tracks = vec![
            track("song.mp3", "Alpha", "Rain (Official Video)", 200.0, 320),
            track("song.opus", "Alpha", "Rain", 201.0, 160),
            track("song.flac", "Alpha", "Rain [dQw4w9WgXcQ]", 200.2, 950),
        ];
        let snap = Snapshot::new(tracks, Vec::new(), Default::default(), Default::default());
        let groups = scan_duplicates(&snap);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].kind, DuplicateKind::CrossFormat);
        assert_eq!(groups[0].keep.format, "flac");
        assert_eq!(groups[0].duplicates.len(), 2);
    }

    #[test]
    fn dedupe_protects_piano_live_instrumental_and_duration_differences() {
        let tracks = vec![
            track("a.mp3", "Band", "Song", 200.0, 320),
            track("b.mp3", "Band", "Song (Piano Version)", 200.0, 320),
            track("c.mp3", "Band", "Song (Live)", 200.0, 320),
            track("d.mp3", "Band", "Song (Instrumental)", 200.0, 320),
            track("e.mp3", "Band", "Song", 260.0, 320),
        ];
        let snap = Snapshot::new(tracks, Vec::new(), Default::default(), Default::default());
        let groups = scan_duplicates(&snap);
        assert!(groups.is_empty(), "expected no false-positive groups, got {groups:?}");
    }

    #[test]
    fn quarantine_and_restore_roundtrip() {
        let root = std::env::temp_dir().join("kyoame-dedupe-roundtrip-test");
        let _ = fs::remove_dir_all(&root);
        let music = root.join("music");
        let quarantine = root.join("quarantine");
        fs::create_dir_all(&music).expect("mkdir music");

        let keep_path = music.join("track.flac");
        let dup_path = music.join("track.mp3");
        fs::write(&keep_path, vec![1u8; 64]).expect("write keep");
        fs::write(&dup_path, vec![2u8; 32]).expect("write dup");

        let tracks = vec![
            track(&keep_path.to_string_lossy(), "Art", "Track", 180.0, 900),
            track(&dup_path.to_string_lossy(), "Art", "Track", 180.0, 320),
        ];
        let snap = Snapshot::new(tracks, vec![music], Default::default(), Default::default());
        let groups = scan_duplicates(&snap);
        assert_eq!(groups.len(), 1);

        let res = move_to_quarantine(&quarantine, &groups).expect("quarantine");
        assert_eq!(res.moved, 1);
        assert_eq!(res.moved_bytes, 32);
        assert_eq!(res.replacements.len(), 1);
        assert!(!dup_path.exists());
        assert!(keep_path.exists());
        assert_eq!(quarantine_summary(&quarantine).files, 1);

        let restored = restore_all(&quarantine).expect("restore");
        assert_eq!(restored, 1);
        assert!(dup_path.exists());
        assert_eq!(fs::read(&dup_path).expect("read dup").len(), 32);
        assert_eq!(quarantine_summary(&quarantine).files, 0);

        let _ = fs::remove_dir_all(&root);
    }
}
