use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::Duration,
};

use rusqlite::{Connection, OpenFlags};

pub type SimilarTrackEntry = ((String, String), f32);

#[derive(Default)]
pub struct EnrichmentGraph {
    pub loaded_dbs: usize,
    pub tagged_tracks: usize,
    pub similar_artist_links: usize,
    pub similar_track_links: usize,
    track_tags: HashMap<String, Vec<(String, f32)>>,
    track_tags_by_meta: HashMap<(String, String), Vec<(String, f32)>>,
    similar_artists: HashMap<String, Vec<(String, f32)>>,
    similar_tracks: HashMap<String, Vec<SimilarTrackEntry>>,
}

impl EnrichmentGraph {
    pub fn is_empty(&self) -> bool {
        self.loaded_dbs == 0
    }

    pub fn tags_for(&self, path: &Path, artist: Option<&str>, title: &str) -> &[(String, f32)] {
        let pk = norm_path_key(path);
        if let Some(tags) = self.track_tags.get(&pk) {
            return tags;
        }
        if let Some(a) = artist {
            let key = (norm_key(a), norm_key(title));
            if let Some(tags) = self.track_tags_by_meta.get(&key) {
                return tags;
            }
        }
        &[]
    }

    pub fn similar_artists_for(&self, artist_name: &str) -> &[(String, f32)] {
        let key = norm_key(artist_name);
        self.similar_artists
            .get(&key)
            .map_or(&[], Vec::as_slice)
    }

    pub fn similar_tracks_for(&self, path: &Path) -> &[SimilarTrackEntry] {
        let pk = norm_path_key(path);
        self.similar_tracks.get(&pk).map_or(&[], Vec::as_slice)
    }
}

pub fn norm_key(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_space = true;
    for ch in s.trim().chars() {
        for lc in ch.to_lowercase() {
            if lc.is_alphanumeric() {
                out.push(lc);
                last_space = false;
            } else if !last_space {
                out.push(' ');
                last_space = true;
            }
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

pub fn norm_path_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .to_lowercase()
}

fn has_table(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [name],
        |_| Ok(()),
    )
    .is_ok()
}

pub fn load_from_folders(
    folders: &[PathBuf],
    library_artists: &HashSet<String>,
) -> EnrichmentGraph {
    let mut graph = EnrichmentGraph::default();
    let mut seen_dbs = HashSet::new();

    for folder in folders {
        let db_path = folder.join("metadata.db");
        if !db_path.is_file() || !seen_dbs.insert(norm_path_key(&db_path)) {
            continue;
        }
        if load_one_db(&db_path, library_artists, &mut graph) {
            graph.loaded_dbs += 1;
        }
    }
    graph.tagged_tracks = graph.track_tags.len();
    graph
}

fn load_one_db(
    db_path: &Path,
    library_artists: &HashSet<String>,
    graph: &mut EnrichmentGraph,
) -> bool {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Ok(conn) = Connection::open_with_flags(db_path, flags) else {
        return false;
    };
    let _ = conn.busy_timeout(Duration::from_secs(2));

    let mut track_meta: HashMap<String, (String, String)> = HashMap::new();
    if has_table(&conn, "tracks")
        && let Ok(mut stmt) = conn.prepare("SELECT path, artist, title FROM tracks")
        && let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })
    {
        for (path, artist, title) in rows.flatten() {
            if let (Some(a), Some(t)) = (artist, title) {
                let ak = norm_key(&a);
                let tk = norm_key(&t);
                if !ak.is_empty() && !tk.is_empty() {
                    track_meta.insert(norm_path_key(Path::new(&path)), (ak, tk));
                }
            }
        }
    }

    if has_table(&conn, "track_tags")
        && let Ok(mut stmt) =
            conn.prepare("SELECT track_path, tag, weight FROM track_tags WHERE weight > 0")
        && let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
    {
        let mut grouped: HashMap<String, HashMap<String, f32>> = HashMap::new();
        for (path, tag, weight) in rows.flatten() {
            let pk = norm_path_key(Path::new(&path));
            let tk = tag.trim().to_lowercase();
            if tk.is_empty() {
                continue;
            }
            let w = (weight as f32).clamp(1.0, 100.0) / 100.0;
            let entry = grouped.entry(pk).or_default();
            let slot = entry.entry(tk).or_insert(0.0);
            if w > *slot {
                *slot = w;
            }
        }
        for (pk, map) in grouped {
            let mut list: Vec<(String, f32)> = map.into_iter().collect();
            list.sort_by(|a, b| b.1.total_cmp(&a.1));
            list.truncate(10);
            if let Some(meta_key) = track_meta.get(&pk) {
                graph
                    .track_tags_by_meta
                    .entry(meta_key.clone())
                    .or_insert_with(|| list.clone());
            }
            graph.track_tags.insert(pk, list);
        }
    }

    if has_table(&conn, "similar_artists")
        && let Ok(mut stmt) = conn.prepare(
            "SELECT artist, similar_artist, match_score FROM similar_artists WHERE match_score >= 0.15",
        )
        && let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, f64>(2)?,
            ))
        })
    {
        let mut grouped: HashMap<String, HashMap<String, f32>> = HashMap::new();
        for (artist, similar, score) in rows.flatten() {
            let ak = norm_key(&artist);
            let sk = norm_key(&similar);
            if ak.is_empty() || sk.is_empty() || ak == sk {
                continue;
            }
            if !library_artists.is_empty()
                && !library_artists.contains(&ak)
                && !library_artists.contains(&sk)
            {
                continue;
            }
            let sc = (score as f32).clamp(0.0, 1.0);
            let entry = grouped.entry(ak).or_default();
            let slot = entry.entry(sk).or_insert(0.0);
            if sc > *slot {
                *slot = sc;
            }
        }
        for (ak, map) in grouped {
            let mut list: Vec<(String, f32)> = map.into_iter().collect();
            list.sort_by(|a, b| b.1.total_cmp(&a.1));
            list.truncate(30);
            graph.similar_artist_links += list.len();
            graph.similar_artists.insert(ak, list);
        }
    }

    if has_table(&conn, "similar_tracks")
        && let Ok(mut stmt) = conn.prepare(
            "SELECT track_path, similar_artist, similar_title, match_score FROM similar_tracks WHERE match_score >= 0.20",
        )
        && let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, f64>(3)?,
            ))
        })
    {
        for (path, similar_artist, similar_title, score) in rows.flatten() {
            let pk = norm_path_key(Path::new(&path));
            let ak = norm_key(&similar_artist);
            let tk = norm_key(&similar_title);
            if ak.is_empty() || tk.is_empty() {
                continue;
            }
            let sc = (score as f32).clamp(0.0, 1.0);
            let list = graph.similar_tracks.entry(pk).or_default();
            list.push(((ak, tk), sc));
            graph.similar_track_links += 1;
        }
        for list in graph.similar_tracks.values_mut() {
            list.sort_by(|a, b| b.1.total_cmp(&a.1));
            list.truncate(20);
        }
    }

    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_metadata_db_returns_empty_graph() {
        let dir = std::env::temp_dir().join("kyoame-enrichment-empty-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let graph = load_from_folders(std::slice::from_ref(&dir), &HashSet::new());
        assert!(graph.is_empty());
        assert_eq!(graph.tagged_tracks, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loads_compatible_metadata_db_and_matches_normalized_paths() {
        let dir = std::env::temp_dir().join("kyoame-enrichment-sample-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let db_path = dir.join("metadata.db");
        let conn = Connection::open(&db_path).expect("open db");
        conn.execute_batch(
            "
            CREATE TABLE tracks (path TEXT PRIMARY KEY, artist TEXT, title TEXT);
            CREATE TABLE track_tags (track_path TEXT, tag TEXT, weight INTEGER, source TEXT);
            CREATE TABLE similar_artists (artist TEXT, similar_artist TEXT, source TEXT, match_score REAL);
            CREATE TABLE similar_tracks (track_path TEXT, similar_artist TEXT, similar_title TEXT, source TEXT, match_score REAL);
            INSERT INTO tracks VALUES ('C:\\Music\\Alpha - One.flac', 'Alpha', 'One');
            INSERT INTO track_tags VALUES ('C:\\Music\\Alpha - One.flac', 'Shoegaze', 80, 'lb');
            INSERT INTO track_tags VALUES ('C:\\Music\\Alpha - One.flac', 'shoegaze', 60, 'mb');
            INSERT INTO track_tags VALUES ('C:\\Music\\Alpha - One.flac', 'Dream Pop', 50, 'lb');
            INSERT INTO similar_artists VALUES ('Alpha', 'Beta', 'listenbrainz', 0.85);
            INSERT INTO similar_tracks VALUES ('C:\\Music\\Alpha - One.flac', 'Beta', 'Two', 'listenbrainz', 0.72);
        ",
        )
        .expect("seed db");
        drop(conn);

        let artists: HashSet<String> = ["alpha".into()].into_iter().collect();
        let graph = load_from_folders(std::slice::from_ref(&dir), &artists);
        assert_eq!(graph.loaded_dbs, 1);
        assert_eq!(graph.tagged_tracks, 1);
        assert_eq!(graph.similar_artist_links, 1);
        assert_eq!(graph.similar_track_links, 1);

        let tags = graph.tags_for(Path::new("c:/music/alpha - one.flac"), None, "One");
        assert_eq!(tags.len(), 2);
        assert_eq!(tags[0].0, "shoegaze");
        assert!((tags[0].1 - 0.80).abs() < 0.01);

        let sim = graph.similar_artists_for("Alpha!");
        assert_eq!(sim.len(), 1);
        assert_eq!(sim[0].0, "beta");

        let sim_t = graph.similar_tracks_for(Path::new("c:/music/alpha - one.flac"));
        assert_eq!(sim_t.len(), 1);
        assert_eq!(sim_t[0].0, ("beta".into(), "two".into()));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
