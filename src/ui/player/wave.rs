use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use crate::{
    library::{
        Snapshot, Track,
        acoustics::{self, AcousticVector, FEATURE_COUNT},
        enrichment::{self, EnrichmentGraph},
    },
    persist::{WaveFreshness, WaveMood, WavePrefs, WaveSeed},
};

pub(super) const WAVE_BATCH_SIZE: usize = 30;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum WaveAnchor {
    #[default]
    None,
    Track(PathBuf),
    Artist(String),
}

pub(super) struct WavePick {
    pub(super) path: PathBuf,
    #[cfg(test)]
    pub(super) reason: &'static str,
}

#[derive(Default)]
pub(super) struct WaveSession {
    pub(super) active: bool,
    pub(super) config: WavePrefs,
    pub(super) anchor: WaveAnchor,
    pub(super) reasons: HashMap<PathBuf, &'static str>,
    session_played: Vec<PathBuf>,
    session_liked: Vec<PathBuf>,
    session_skipped: Vec<PathBuf>,
    pub(super) consecutive_skips: u8,
}

impl WaveSession {
    pub(super) fn reset_for_start(&mut self, config: WavePrefs, anchor: WaveAnchor) {
        self.active = true;
        self.config = config;
        self.anchor = anchor;
        self.reasons.clear();
        self.session_played.clear();
        self.session_liked.clear();
        self.session_skipped.clear();
        self.consecutive_skips = 0;
    }

    pub(super) fn deactivate(&mut self) {
        self.active = false;
        self.consecutive_skips = 0;
    }

    pub(super) fn reason_for(&self, path: &Path) -> &'static str {
        self.reasons
            .get(path)
            .copied()
            .unwrap_or("микс коллекции")
    }

    pub(super) fn record_played(&mut self, path: &Path) {
        self.session_played.retain(|p| p != path);
        self.session_played.push(path.to_owned());
        if self.session_played.len() > 200 {
            let overflow = self.session_played.len() - 200;
            self.session_played.drain(..overflow);
        }
    }

    pub(super) fn record_feedback(
        &mut self,
        path: &Path,
        ratio: f32,
        skipped: bool,
        disliked: bool,
    ) {
        self.record_played(path);
        if disliked {
            self.session_skipped.retain(|p| p != path);
            self.session_skipped.push(path.to_owned());
            self.consecutive_skips = self.consecutive_skips.saturating_add(1);
        } else if skipped {
            self.session_skipped.retain(|p| p != path);
            self.session_skipped.push(path.to_owned());
            self.consecutive_skips = self.consecutive_skips.saturating_add(1);
        } else if ratio >= 0.60 {
            self.session_liked.retain(|p| p != path);
            self.session_liked.push(path.to_owned());
            self.consecutive_skips = 0;
        }
        if self.session_skipped.len() > 40 {
            let overflow = self.session_skipped.len() - 40;
            self.session_skipped.drain(..overflow);
        }
        if self.session_liked.len() > 40 {
            let overflow = self.session_liked.len() - 40;
            self.session_liked.drain(..overflow);
        }
    }
}

pub(super) fn seed_label(seed: WaveSeed) -> &'static str {
    match seed {
        WaveSeed::All => "Вся коллекция",
        WaveSeed::Favorites => "Избранное",
        WaveSeed::Added => "Новое",
        WaveSeed::Discovery => "Открытия",
    }
}

pub(super) fn mood_label(mood: WaveMood) -> &'static str {
    match mood {
        WaveMood::Any => "Любое",
        WaveMood::Calm => "Спокойное",
        WaveMood::Energetic => "Бодрое",
        WaveMood::Nocturnal => "Ночное",
        WaveMood::Bright => "Светлое",
    }
}

pub(super) fn freshness_label(freshness: WaveFreshness) -> &'static str {
    match freshness {
        WaveFreshness::Balanced => "Баланс",
        WaveFreshness::Familiar => "Знакомое",
        WaveFreshness::Unexplored => "Незнакомое",
    }
}

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 { 0x9E37_79B9_7F4A_7C15 } else { seed })
    }

    fn next_f32(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        ((x >> 40) as f32) / ((1u32 << 24) as f32)
    }
}

fn norm_artist(track: &Track) -> Option<String> {
    track
        .artist
        .as_deref()
        .map(enrichment::norm_key)
        .filter(|s| !s.is_empty())
}

fn collect_tags(track: &Track, enrichment: &EnrichmentGraph) -> Vec<(String, f32)> {
    let mut map: HashMap<String, f32> = HashMap::new();
    if let Some(genre) = &track.genre {
        for part in genre.split([',', ';', '/']) {
            let g = part.trim().to_lowercase();
            if !g.is_empty() {
                map.entry(g).or_insert(0.85);
            }
        }
    }
    for (tag, weight) in enrichment.tags_for(&track.path, track.artist.as_deref(), &track.title) {
        let slot = map.entry(tag.clone()).or_insert(0.0);
        if *weight > *slot {
            *slot = *weight;
        }
    }
    map.into_iter().collect()
}

fn tag_matches_kw(tag: &str, kw: &str) -> bool {
    let norm_tag = enrichment::norm_key(tag);
    let norm_kw = enrichment::norm_key(kw);
    if norm_tag.is_empty() || norm_kw.is_empty() {
        return false;
    }
    let padded_tag = format!(" {norm_tag} ");
    let padded_kw = format!(" {norm_kw} ");
    padded_tag.contains(&padded_kw)
}

fn mood_tag_score(tags: &[(String, f32)], mood: WaveMood) -> Option<(f32, bool)> {
    if mood == WaveMood::Any || tags.is_empty() {
        return None;
    }
    let (positive, negative): (&[&str], &[&str]) = match mood {
        WaveMood::Any => (&[], &[]),
        WaveMood::Calm => (
            &[
                "ambient",
                "chill",
                "chillout",
                "downtempo",
                "acoustic",
                "piano",
                "ballad",
                "lofi",
                "lo-fi",
                "folk",
                "classical",
                "calm",
                "soft",
                "dream pop",
                "shoegaze",
                "slowcore",
                "sleep",
                "meditation",
                "new age",
                "instrumental",
            ],
            &[
                "dubstep",
                "brostep",
                "riddim",
                "edm",
                "electro house",
                "big room",
                "metal",
                "heavy metal",
                "death metal",
                "thrash metal",
                "metalcore",
                "punk",
                "hardcore",
                "hardstyle",
                "breakcore",
                "drum and bass",
                "dnb",
                "neurofunk",
                "phonk",
                "drift phonk",
                "hyperpop",
                "nightcore",
                "rave",
                "techno",
                "eurobeat",
                "industrial",
                "trap",
            ],
        ),
        WaveMood::Energetic => (
            &[
                "rock",
                "metal",
                "punk",
                "edm",
                "dubstep",
                "brostep",
                "electronic",
                "dance",
                "techno",
                "trance",
                "drum and bass",
                "dnb",
                "breakcore",
                "hardcore",
                "hardstyle",
                "phonk",
                "hyperpop",
                "j-rock",
                "eurobeat",
                "hip-hop",
                "rap",
                "rave",
                "electro house",
                "industrial",
            ],
            &[
                "ambient",
                "dark ambient",
                "sleep",
                "meditation",
                "lullaby",
                "drone",
                "downtempo",
                "chillout",
                "slowcore",
                "calm",
                "ballad",
            ],
        ),
        WaveMood::Nocturnal => (
            &[
                "dark ambient",
                "ambient",
                "night",
                "nocturnal",
                "witch house",
                "post-punk",
                "synthwave",
                "darkwave",
                "coldwave",
                "trip-hop",
                "downtempo",
                "dub techno",
                "ambient dub",
                "dark jazz",
                "noir",
                "shoegaze",
                "dream pop",
                "atmospheric",
                "melancholic",
                "chillout",
                "lo-fi",
                "lofi",
                "minimal",
                "slowcore",
                "ethereal",
            ],
            &[
                "dubstep",
                "brostep",
                "riddim",
                "edm",
                "electro house",
                "big room",
                "hardstyle",
                "hardcore",
                "happy hardcore",
                "gabber",
                "speedcore",
                "breakcore",
                "drum and bass",
                "dnb",
                "neurofunk",
                "metal",
                "heavy metal",
                "death metal",
                "thrash metal",
                "metalcore",
                "punk",
                "pop punk",
                "eurobeat",
                "phonk",
                "drift phonk",
                "hyperpop",
                "nightcore",
                "rave",
                "party",
                "bubblegum pop",
                "k-pop",
                "happy",
                "upbeat",
            ],
        ),
        WaveMood::Bright => (
            &[
                "pop",
                "indie pop",
                "city pop",
                "funk",
                "disco",
                "j-pop",
                "k-pop",
                "vocaloid",
                "happy",
                "upbeat",
                "summer",
                "synthpop",
                "soul",
                "house",
                "future bass",
                "nu-disco",
                "electropop",
                "shibuya-kei",
            ],
            &[
                "dark ambient",
                "black metal",
                "death metal",
                "doom metal",
                "witch house",
                "darkwave",
                "industrial",
                "noise",
                "depressive",
                "funeral doom",
                "brostep",
                "dubstep",
            ],
        ),
    };
    let mut best_pos = 0.0f32;
    let mut has_pos = false;
    let mut has_anti = false;
    for (tag, weight) in tags {
        if negative.iter().any(|kw| tag_matches_kw(tag, kw)) {
            has_anti = true;
        }
        if positive.iter().any(|kw| tag_matches_kw(tag, kw)) {
            has_pos = true;
            best_pos = best_pos.max(*weight);
        }
    }
    if has_anti {
        Some((0.06, true))
    } else if has_pos {
        Some(((0.72 + 0.28 * best_pos).clamp(0.0, 1.0), false))
    } else {
        None
    }
}

struct TasteProfile {
    artist_weights: HashMap<String, f32>,
    similar_artist_scores: HashMap<String, f32>,
    similar_track_scores: HashMap<(String, String), f32>,
    tag_weights: HashMap<String, f32>,
    centroid: Option<AcousticVector>,
    skipped_vectors: Vec<AcousticVector>,
}

fn build_profile(
    session: &WaveSession,
    catalog: &Snapshot,
    enrichment: &EnrichmentGraph,
    hour_bucket: usize,
) -> TasteProfile {
    let mut artist_weights: HashMap<String, f32> = HashMap::new();
    let mut similar_artist_scores: HashMap<String, f32> = HashMap::new();
    let mut similar_track_scores: HashMap<(String, String), f32> = HashMap::new();
    let mut tag_weights: HashMap<String, f32> = HashMap::new();
    let mut vec_sum = [0.0f32; FEATURE_COUNT];
    let mut vec_weight = 0.0f32;
    let mut skipped_vectors = Vec::new();

    let mut push_seed = |track: &Track, w: f32| {
        if w <= 0.0 {
            return;
        }
        if let Some(ak) = norm_artist(track) {
            *artist_weights.entry(ak.clone()).or_insert(0.0) += w;
            for (sim_a, sim_score) in enrichment.similar_artists_for(&ak) {
                let contrib = sim_score * w;
                let slot = similar_artist_scores.entry(sim_a.clone()).or_insert(0.0);
                if contrib > *slot {
                    *slot = contrib;
                }
            }
        }
        for (sim_key, sim_score) in enrichment.similar_tracks_for(&track.path) {
            let contrib = sim_score * w;
            let slot = similar_track_scores.entry(sim_key.clone()).or_insert(0.0);
            if contrib > *slot {
                *slot = contrib;
            }
        }
        for (tag, tw) in collect_tags(track, enrichment) {
            *tag_weights.entry(tag).or_insert(0.0) += w * tw;
        }
        if let Some(v) = track.acoustics {
            for i in 0..FEATURE_COUNT {
                vec_sum[i] += v[i] * w;
            }
            vec_weight += w;
        }
    };

    let mut artist_penalties: Vec<(String, f32)> = Vec::new();
    let mut tag_penalties: Vec<(String, f32)> = Vec::new();
    let mut artist_boosts: Vec<(String, f32)> = Vec::new();
    let mut sim_artist_boosts: Vec<(String, f32)> = Vec::new();

    // Anchor has strongest influence
    match &session.anchor {
        WaveAnchor::Track(path) => {
            if let Some(t) = catalog.track(path) {
                push_seed(t, 4.0);
            }
        }
        WaveAnchor::Artist(name) => {
            let ak = enrichment::norm_key(name);
            artist_boosts.push((ak.clone(), 3.0));
            for (sim_a, sim_score) in enrichment.similar_artists_for(&ak) {
                sim_artist_boosts.push((sim_a.clone(), sim_score * 3.5));
            }
            for t in &catalog.tracks {
                if !t.missing && norm_artist(t).as_deref() == Some(ak.as_str()) {
                    push_seed(t, 0.8);
                }
            }
        }
        WaveAnchor::None => {}
    }

    // Session likes
    for path in &session.session_liked {
        if let Some(t) = catalog.track(path) {
            push_seed(t, 2.2);
        }
    }

    // Favorites
    for path in &catalog.favorites {
        if let Some(t) = catalog.track(path) {
            push_seed(t, 1.4);
        }
    }

    // Long-term listening behavior
    for (path, beh) in &catalog.behavior {
        let Some(t) = catalog.track(path) else {
            continue;
        };
        if beh.completions > 0 {
            let hour_bonus = if beh.hour_hits[hour_bucket] > 0 {
                1.35
            } else {
                1.0
            };
            push_seed(t, (0.45 * beh.completions.min(5) as f32) * hour_bonus);
        }
        if beh.early_skips > beh.completions {
            let penalty = -0.35 * (beh.early_skips - beh.completions).min(4) as f32;
            if let Some(ak) = norm_artist(t) {
                artist_penalties.push((ak, penalty));
            }
            for (tag, tw) in collect_tags(t, enrichment) {
                tag_penalties.push((tag, penalty * tw * 0.5));
            }
        }
    }

    drop(push_seed);

    for (ak, boost) in artist_boosts {
        *artist_weights.entry(ak).or_insert(0.0) += boost;
    }
    for (sim_a, boost) in sim_artist_boosts {
        let slot = similar_artist_scores.entry(sim_a).or_insert(0.0);
        *slot = slot.max(boost);
    }
    for (ak, penalty) in artist_penalties {
        *artist_weights.entry(ak).or_insert(0.0) += penalty;
    }
    for (tag, penalty) in tag_penalties {
        *tag_weights.entry(tag).or_insert(0.0) += penalty;
    }

    // Explicit dislikes
    for path in &catalog.dislikes {
        if let Some(t) = catalog.track(path) {
            if let Some(ak) = norm_artist(t) {
                *artist_weights.entry(ak).or_insert(0.0) -= 1.2;
            }
            if let Some(v) = t.acoustics {
                skipped_vectors.push(v);
            }
        }
    }

    // Session skips push Wave away from skipped acoustic cluster
    for path in &session.session_skipped {
        if let Some(t) = catalog.track(path) {
            if let Some(ak) = norm_artist(t) {
                *artist_weights.entry(ak).or_insert(0.0) -= 0.7;
            }
            if let Some(v) = t.acoustics {
                skipped_vectors.push(v);
            }
        }
    }

    // Normalize positive/negative tag weights into roughly [-1, 1]
    let max_tag = tag_weights
        .values()
        .map(|v| v.abs())
        .fold(0.0f32, f32::max);
    if max_tag > 0.0 {
        for v in tag_weights.values_mut() {
            *v = (*v / max_tag).clamp(-1.0, 1.0);
        }
    }

    let max_sim_a = similar_artist_scores
        .values()
        .copied()
        .fold(0.0f32, f32::max);
    if max_sim_a > 0.0 {
        for v in similar_artist_scores.values_mut() {
            *v = (*v / max_sim_a).clamp(0.0, 1.0);
        }
    }

    let max_sim_t = similar_track_scores
        .values()
        .copied()
        .fold(0.0f32, f32::max);
    if max_sim_t > 0.0 {
        for v in similar_track_scores.values_mut() {
            *v = (*v / max_sim_t).clamp(0.0, 1.0);
        }
    }

    let centroid = (vec_weight > 0.0).then(|| {
        let mut c = [0.0f32; FEATURE_COUNT];
        for i in 0..FEATURE_COUNT {
            c[i] = (vec_sum[i] / vec_weight).clamp(0.0, 1.0);
        }
        c
    });

    TasteProfile {
        artist_weights,
        similar_artist_scores,
        similar_track_scores,
        tag_weights,
        centroid,
        skipped_vectors,
    }
}

struct Candidate<'a> {
    track: &'a Track,
    artist_key: Option<String>,
    album_key: Option<String>,
    base_score: f32,
    reason: &'static str,
    familiarity: f32,
}

pub(super) fn generate_batch(
    session: &mut WaveSession,
    catalog: &Snapshot,
    enrichment: &EnrichmentGraph,
    current_hour: u8,
    batch_size: usize,
    rng_seed: u64,
) -> Vec<WavePick> {
    if batch_size == 0 {
        return Vec::new();
    }
    let hour_bucket = ((current_hour.min(23) as usize) / 6).min(3);
    let profile = build_profile(session, catalog, enrichment, hour_bucket);
    let added_set: HashSet<&Path> = catalog.added.iter().map(PathBuf::as_path).collect();
    let recent_set: HashSet<&Path> = catalog.recent.iter().map(PathBuf::as_path).collect();

    // Base eligible list (non-missing, not disliked)
    let all_eligible: Vec<&Track> = catalog
        .tracks
        .iter()
        .filter(|t| !t.missing && !catalog.dislikes.contains(&t.path))
        .collect();
    if all_eligible.is_empty() {
        return Vec::new();
    }

    // Apply seed filter (with clean fallback if seed pool is empty)
    let seed_pool: Vec<&Track> = match session.config.seed {
        WaveSeed::All => all_eligible.clone(),
        WaveSeed::Favorites => {
            let favs: Vec<&Track> = all_eligible
                .iter()
                .copied()
                .filter(|t| catalog.favorites.contains(&t.path))
                .collect();
            if favs.is_empty() {
                all_eligible.clone()
            } else {
                favs
            }
        }
        WaveSeed::Added => {
            let added: Vec<&Track> = all_eligible
                .iter()
                .copied()
                .filter(|t| added_set.contains(t.path.as_path()))
                .collect();
            if added.is_empty() {
                all_eligible.clone()
            } else {
                added
            }
        }
        WaveSeed::Discovery => {
            let disc: Vec<&Track> = all_eligible
                .iter()
                .copied()
                .filter(|t| {
                    !recent_set.contains(t.path.as_path())
                        && catalog
                            .behavior
                            .get(&t.path)
                            .is_none_or(|b| b.plays == 0)
                })
                .collect();
            if disc.is_empty() {
                all_eligible.clone()
            } else {
                disc
            }
        }
    };

    // Soft anti-repeat: exclude recent session tracks unless pool is tiny
    let anti_limit = (seed_pool.len() / 3).min(40);
    let mut anti_repeat: HashSet<&Path> = session
        .session_played
        .iter()
        .rev()
        .take(anti_limit)
        .map(PathBuf::as_path)
        .collect();
    if let WaveAnchor::Track(anchor_path) = &session.anchor
        && seed_pool.len() > 1
    {
        anti_repeat.insert(anchor_path.as_path());
    }

    let pool: Vec<&Track> = {
        let filtered: Vec<&Track> = seed_pool
            .iter()
            .copied()
            .filter(|t| !anti_repeat.contains(t.path.as_path()))
            .collect();
        if filtered.len() >= batch_size.min(seed_pool.len()) {
            filtered
        } else {
            seed_pool
        }
    };

    let unique_artists: HashSet<String> = pool.iter().filter_map(|t| norm_artist(t)).collect();
    let enforce_artist_spacing = unique_artists.len() >= 6;

    let mut candidates: Vec<Candidate<'_>> = Vec::with_capacity(pool.len());
    for track in pool {
        let artist_key = norm_artist(track);
        let album_key = track
            .album
            .as_deref()
            .map(enrichment::norm_key)
            .filter(|s| !s.is_empty());
        let is_fav = catalog.favorites.contains(&track.path);
        let is_added = added_set.contains(track.path.as_path());
        let beh = catalog.behavior.get(&track.path);
        let familiarity = beh.map_or(
            if is_fav || recent_set.contains(track.path.as_path()) {
                0.7
            } else {
                0.0
            },
            |b| (b.plays as f32 / 5.0).clamp(0.0, 1.0),
        );

        let mut weighted_sum = 0.0f32;
        let mut weight_total = 0.0f32;
        let mut best_reason = match session.config.seed {
            WaveSeed::Favorites => "избранное",
            WaveSeed::Added => "новинка",
            WaveSeed::Discovery => "открытие",
            WaveSeed::All => "микс коллекции",
        };
        let mut best_contrib = 0.0f32;

        // A. Behavior & freshness
        let mut beh_score = 0.50f32;
        if is_fav {
            beh_score += 0.25;
            if 0.25 > best_contrib {
                best_contrib = 0.25;
                best_reason = "избранное";
            }
        }
        if let Some(b) = beh {
            beh_score += (b.avg_ratio - 0.45) * 0.40;
            if b.early_skips > b.completions {
                beh_score -= 0.22 * (b.early_skips - b.completions).min(3) as f32;
            }
            if b.hour_hits[hour_bucket] > 0 {
                beh_score += 0.10;
            }
        }
        match session.config.freshness {
            WaveFreshness::Balanced => {
                if familiarity < 0.25 {
                    beh_score += 0.06;
                }
            }
            WaveFreshness::Familiar => {
                beh_score += familiarity * 0.30 - (1.0 - familiarity) * 0.12;
            }
            WaveFreshness::Unexplored => {
                beh_score += (1.0 - familiarity) * 0.32 - familiarity * 0.22;
                if familiarity < 0.10 && 0.22 > best_contrib {
                    best_contrib = 0.22;
                    best_reason = "открытие";
                }
            }
        }
        let beh_score = beh_score.clamp(0.0, 1.0);
        weighted_sum += beh_score * 0.24;
        weight_total += 0.24;

        // B. Acoustic similarity (and mood combined with tags/LUFS below)
        let mut acoustic_mood: Option<f32> = None;
        if let Some(v) = track.acoustics {
            if let Some(centroid) = &profile.centroid {
                let mut sim = acoustics::acoustic_similarity(&v, centroid);
                if !profile.skipped_vectors.is_empty() {
                    let max_skip_sim = profile
                        .skipped_vectors
                        .iter()
                        .map(|sv| acoustics::acoustic_similarity(&v, sv))
                        .fold(0.0f32, f32::max);
                    if max_skip_sim > 0.65 {
                        sim = (sim - (max_skip_sim - 0.65) * 2.6).clamp(0.0, 1.0);
                    }
                }
                weighted_sum += sim * 0.30;
                weight_total += 0.30;
                if sim > 0.68 && sim * 0.30 > best_contrib {
                    best_contrib = sim * 0.30;
                    best_reason = "по звучанию";
                }
            } else if !profile.skipped_vectors.is_empty() {
                let max_skip_sim = profile
                    .skipped_vectors
                    .iter()
                    .map(|sv| acoustics::acoustic_similarity(&v, sv))
                    .fold(0.0f32, f32::max);
                let avoid = (1.0 - max_skip_sim).clamp(0.0, 1.0);
                weighted_sum += avoid * 0.36;
                weight_total += 0.36;
            }
            if session.config.mood != WaveMood::Any {
                acoustic_mood = Some(acoustics::mood_fit(&v, session.config.mood));
            }
        } else if session.config.mood != WaveMood::Any
            && let Some(lufs) = track.lufs
        {
            acoustic_mood = Some(acoustics::lufs_mood_fit(lufs, session.config.mood));
        }

        // C. Genre & optional enrichment tags
        let tags = collect_tags(track, enrichment);
        let mut tag_mood: Option<(f32, bool)> = None;
        if !tags.is_empty() {
            if !profile.tag_weights.is_empty() {
                let mut acc = 0.0f32;
                let mut den = 0.0f32;
                for (tag, tw) in &tags {
                    if let Some(&pref) = profile.tag_weights.get(tag) {
                        acc += pref * tw;
                        den += tw;
                    }
                }
                if den > 0.0 {
                    let tag_score = ((acc / den) * 0.5 + 0.5).clamp(0.0, 1.0);
                    weighted_sum += tag_score * 0.24;
                    weight_total += 0.24;
                    if tag_score > 0.66 && tag_score * 0.24 > best_contrib {
                        best_contrib = tag_score * 0.24;
                        best_reason = "любимый жанр";
                    }
                }
            }
            tag_mood = mood_tag_score(&tags, session.config.mood);
        }

        // Unified strong mood scoring (prevents unanalyzed or anti-mood tracks sneaking in)
        if session.config.mood != WaveMood::Any {
            let mood_score = match (acoustic_mood, tag_mood) {
                (Some(ac), Some((ts, true))) => (ac * 0.25 + ts * 0.75).min(0.12),
                (None, Some((ts, true))) => ts.min(0.12),
                (Some(ac), Some((ts, false))) => (0.65 * ac + 0.35 * ts).clamp(0.0, 1.0),
                (Some(ac), None) => ac,
                (None, Some((ts, false))) => ts,
                (None, None) => 0.34,
            };
            weighted_sum += mood_score * 0.58;
            weight_total += 0.58;
            if mood_score >= 0.65 && mood_score * 0.58 > best_contrib {
                best_contrib = mood_score * 0.58;
                best_reason = "по настроению";
            }
        }

        // D. Artist & track graph proximity
        if let Some(ak) = &artist_key {
            let meta_key = (ak.clone(), enrichment::norm_key(&track.title));
            if let Some(&ts) = profile.similar_track_scores.get(&meta_key) {
                weighted_sum += ts * 0.34;
                weight_total += 0.34;
                if ts * 0.34 > best_contrib {
                    best_contrib = ts * 0.34;
                    best_reason = "похожий трек";
                }
            }
            if let Some(&sa) = profile.similar_artist_scores.get(ak) {
                weighted_sum += sa * 0.30;
                weight_total += 0.30;
                if sa * 0.30 > best_contrib {
                    best_reason = "похожий артист";
                }
            }
            if let Some(&aw) = profile.artist_weights.get(ak) {
                let norm_aw = (aw / 3.0).clamp(-1.0, 1.0) * 0.5 + 0.5;
                weighted_sum += norm_aw * 0.16;
                weight_total += 0.16;
            }
        }

        if is_added && session.config.seed == WaveSeed::Added {
            best_reason = "новинка";
        }

        let base_score = if weight_total > 0.0 {
            (weighted_sum / weight_total).clamp(0.0, 1.0)
        } else {
            0.5
        };

        candidates.push(Candidate {
            track,
            artist_key,
            album_key,
            base_score,
            reason: best_reason,
            familiarity,
        });
    }

    let mut rng = Rng::new(rng_seed);
    let target = batch_size.min(candidates.len());
    let mut picked: Vec<WavePick> = Vec::with_capacity(target);
    let mut used = vec![false; candidates.len()];
    let mut recent_artists: Vec<Option<String>> = Vec::new();
    let mut last_album: Option<String> = None;

    let mut base_temp = if session.consecutive_skips >= 2 {
        0.38
    } else {
        match session.config.freshness {
            WaveFreshness::Familiar => 0.14,
            WaveFreshness::Balanced => 0.22,
            WaveFreshness::Unexplored => 0.32,
        }
    };
    if session.config.mood != WaveMood::Any {
        base_temp *= 0.70;
    }

    for slot in 0..target {
        let inject_discovery = slot > 0 && slot % 5 == 4 && session.config.freshness != WaveFreshness::Familiar;
        let mut scored: Vec<(usize, f32)> = Vec::new();
        for (idx, c) in candidates.iter().enumerate() {
            if used[idx] {
                continue;
            }
            let mut s = c.base_score;
            if inject_discovery && c.familiarity < 0.15 {
                s += 0.18;
            }
            if enforce_artist_spacing
                && let Some(ak) = &c.artist_key
            {
                let gap = recent_artists
                    .iter()
                    .rev()
                    .take(4)
                    .position(|prev| prev.as_deref() == Some(ak.as_str()));
                if let Some(g) = gap {
                    s -= 0.45 / (g as f32 + 1.0);
                }
            }
            if let (Some(ab), Some(last)) = (&c.album_key, &last_album)
                && ab == last
            {
                s -= 0.25;
            }
            scored.push((idx, s));
        }
        if scored.is_empty() {
            break;
        }
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
        let top_k = scored.len().min(if session.config.mood != WaveMood::Any {
            8
        } else {
            12
        });
        let max_s = scored[0].1;
        let mut probs: Vec<f32> = Vec::with_capacity(top_k);
        let mut sum_p = 0.0f32;
        for &(_, s) in &scored[..top_k] {
            let p = ((s - max_s) / base_temp).exp();
            probs.push(p);
            sum_p += p;
        }
        let roll = rng.next_f32() * sum_p;
        let mut acc = 0.0f32;
        let mut chosen_local = 0usize;
        for (i, &p) in probs.iter().enumerate() {
            acc += p;
            if roll <= acc {
                chosen_local = i;
                break;
            }
        }
        let chosen_idx = scored[chosen_local].0;
        used[chosen_idx] = true;
        let chosen = &candidates[chosen_idx];
        let reason = if inject_discovery && chosen.familiarity < 0.15 {
            "открытие"
        } else {
            chosen.reason
        };
        session.reasons.insert(chosen.track.path.clone(), reason);
        recent_artists.push(chosen.artist_key.clone());
        last_album = chosen.album_key.clone();
        picked.push(WavePick {
            path: chosen.track.path.clone(),
            #[cfg(test)]
            reason,
        });
    }

    picked
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::TrackBehavior;

    fn make_track(path: &str, artist: &str, album: &str, genre: Option<&str>, acoustics: Option<AcousticVector>) -> Track {
        Track {
            path: path.into(),
            title: path.into(),
            artist: Some(artist.into()),
            album: Some(album.into()),
            genre: genre.map(str::to_owned),
            acoustics,
            duration: Some(180.0),
            ..Track::default()
        }
    }

    fn calm_vec() -> AcousticVector {
        [0.2, 0.25, 0.2, 0.25, 0.1, 0.15, 0.2, 0.4, 0.35, 0.15, 0.15, 0.15]
    }

    fn energetic_vec() -> AcousticVector {
        [0.9, 0.6, 0.75, 0.8, 0.3, 0.5, 0.7, 0.3, 0.3, 0.6, 0.85, 0.9]
    }

    #[test]
    fn wave_works_without_metadata_db_or_tags_using_acoustics_and_behavior() {
        let tracks = vec![
            make_track("anchor.flac", "A1", "Alb1", None, Some(calm_vec())),
            make_track("calm_match.flac", "A2", "Alb2", None, Some(calm_vec())),
            make_track("loud_other.flac", "A3", "Alb3", None, Some(energetic_vec())),
        ];
        let mut snap = Snapshot::new(tracks, Vec::new(), Default::default(), Default::default());
        snap.favorites.insert("anchor.flac".into());
        let mut session = WaveSession::default();
        session.reset_for_start(WavePrefs::default(), WaveAnchor::Track("anchor.flac".into()));

        let batch = generate_batch(&mut session, &snap, &EnrichmentGraph::default(), 22, 2, 42);
        assert_eq!(batch.len(), 2);
        assert_eq!(batch[0].path, PathBuf::from("calm_match.flac"));
    }

    #[test]
    fn wave_moods_differentiate_calm_vs_energetic_tracks() {
        let tracks = vec![
            make_track("calm1.flac", "C1", "AC1", Some("ambient"), Some(calm_vec())),
            make_track("calm2.flac", "C2", "AC2", Some("piano"), Some(calm_vec())),
            make_track("ener1.flac", "E1", "AE1", Some("rock"), Some(energetic_vec())),
            make_track("ener2.flac", "E2", "AE2", Some("metal"), Some(energetic_vec())),
        ];
        let snap = Snapshot::new(tracks, Vec::new(), Default::default(), Default::default());
        let mut calm_hits = 0;
        let mut ener_hits = 0;
        for seed in 1..=20u64 {
            let mut s1 = WaveSession::default();
            s1.reset_for_start(
                WavePrefs {
                    mood: WaveMood::Calm,
                    ..Default::default()
                },
                WaveAnchor::None,
            );
            let b1 = generate_batch(&mut s1, &snap, &EnrichmentGraph::default(), 23, 1, seed);
            if b1[0].path.to_string_lossy().starts_with("calm") {
                calm_hits += 1;
            }

            let mut s2 = WaveSession::default();
            s2.reset_for_start(
                WavePrefs {
                    mood: WaveMood::Energetic,
                    ..Default::default()
                },
                WaveAnchor::None,
            );
            let b2 = generate_batch(&mut s2, &snap, &EnrichmentGraph::default(), 14, 1, seed);
            if b2[0].path.to_string_lossy().starts_with("ener") {
                ener_hits += 1;
            }
        }
        assert!(calm_hits >= 15, "calm hits {calm_hits}/20");
        assert!(ener_hits >= 15, "energetic hits {ener_hits}/20");
    }

    #[test]
    fn wave_respects_dislikes_and_artist_spacing() {
        let mut tracks = Vec::new();
        for i in 0..8 {
            tracks.push(make_track(
                &format!("a{i}.flac"),
                &format!("Artist{i}"),
                &format!("Album{i}"),
                Some("indie"),
                Some(calm_vec()),
            ));
        }
        // Extra tracks by Artist0 to test spacing
        tracks.push(make_track("a0_2.flac", "Artist0", "Album0b", Some("indie"), Some(calm_vec())));
        tracks.push(make_track("a0_3.flac", "Artist0", "Album0c", Some("indie"), Some(calm_vec())));
        let mut snap = Snapshot::new(tracks, Vec::new(), Default::default(), Default::default());
        snap.dislikes.insert("a1.flac".into());
        snap.favorites.insert("a0.flac".into());
        snap.behavior.insert(
            "a0.flac".into(),
            TrackBehavior {
                plays: 5,
                completions: 5,
                avg_ratio: 1.0,
                ..Default::default()
            },
        );
        let mut session = WaveSession::default();
        session.reset_for_start(WavePrefs::default(), WaveAnchor::None);
        let batch = generate_batch(&mut session, &snap, &EnrichmentGraph::default(), 12, 8, 7);
        assert!(batch.iter().all(|p| p.path != Path::new("a1.flac")));
        for w in batch.windows(2) {
            let a = snap.track(&w[0].path).and_then(|t| t.artist.as_deref());
            let b = snap.track(&w[1].path).and_then(|t| t.artist.as_deref());
            assert_ne!(a, b, "consecutive picks should not share artist");
        }
    }

    #[test]
    fn wave_adapts_away_from_skipped_cluster() {
        let tracks = vec![
            make_track("loud_bad.flac", "L1", "AL1", None, Some(energetic_vec())),
            make_track("loud_twin.flac", "L2", "AL2", None, Some(energetic_vec())),
            make_track("calm_safe.flac", "C1", "AC1", None, Some(calm_vec())),
        ];
        let snap = Snapshot::new(tracks, Vec::new(), Default::default(), Default::default());
        let mut session = WaveSession::default();
        session.reset_for_start(WavePrefs::default(), WaveAnchor::None);
        session.record_feedback(Path::new("loud_bad.flac"), 0.05, true, true);
        session.record_feedback(Path::new("loud_bad.flac"), 0.05, true, true);

        let batch = generate_batch(&mut session, &snap, &EnrichmentGraph::default(), 18, 1, 11);
        assert_eq!(batch[0].path, PathBuf::from("calm_safe.flac"));
    }

    #[test]
    fn wave_uses_optional_enrichment_graph_when_present() {
        let dir = std::env::temp_dir().join("kyoame-wave-enrichment-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let db_path = dir.join("metadata.db");
        let conn = rusqlite::Connection::open(&db_path).expect("open db");
        conn.execute_batch(
            "
            CREATE TABLE tracks (path TEXT PRIMARY KEY, artist TEXT, title TEXT);
            CREATE TABLE track_tags (track_path TEXT, tag TEXT, weight INTEGER, source TEXT);
            CREATE TABLE similar_artists (artist TEXT, similar_artist TEXT, source TEXT, match_score REAL);
            CREATE TABLE similar_tracks (track_path TEXT, similar_artist TEXT, similar_title TEXT, source TEXT, match_score REAL);
            INSERT INTO similar_artists VALUES ('seed artist', 'graph neighbor', 'lb', 0.99);
        ",
        )
        .expect("seed db");
        drop(conn);

        let tracks = vec![
            make_track("seed.flac", "Seed Artist", "S1", None, None),
            make_track("neighbor.flac", "Graph Neighbor", "N1", None, None),
            make_track("stranger.flac", "Total Stranger", "X1", None, None),
        ];
        let snap = Snapshot::new(tracks, vec![dir.clone()], Default::default(), Default::default());
        let mut lib_artists = HashSet::new();
        lib_artists.insert("seed artist".into());
        lib_artists.insert("graph neighbor".into());
        let graph = crate::library::enrichment::load_from_folders(std::slice::from_ref(&dir), &lib_artists);
        assert!(!graph.is_empty());

        let mut session = WaveSession::default();
        session.reset_for_start(WavePrefs::default(), WaveAnchor::Track("seed.flac".into()));
        let batch = generate_batch(&mut session, &snap, &graph, 20, 2, 1);
        assert_eq!(batch[0].path, PathBuf::from("neighbor.flac"));
        assert_eq!(batch[0].reason, "похожий артист");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nocturnal_rejects_loud_dubstep_banger_even_without_acoustics() {
        assert!(!tag_matches_kw("dubstep", "dub"));
        assert!(tag_matches_kw("ambient dub", "dub"));
        assert!(!tag_matches_kw("hyperpop", "pop"));
        assert!(tag_matches_kw("post-rock", "post rock"));

        for with_acoustics in [false, true] {
            let mut banger = make_track(
                "bangarang.mp3",
                "Skrillex",
                "Bangarang",
                Some("dubstep"),
                with_acoustics.then(energetic_vec),
            );
            banger.lufs = Some(-5.2);

            let mut nocturnal = make_track(
                "night_walk.flac",
                "Night Artist",
                "Midnight",
                Some("darkwave"),
                with_acoustics.then(calm_vec),
            );
            nocturnal.lufs = Some(-16.0);

            let snap = Snapshot::new(
                vec![banger, nocturnal],
                Vec::new(),
                Default::default(),
                Default::default(),
            );
            let mut banger_first = 0;
            for seed in 1..=20u64 {
                let mut session = WaveSession::default();
                session.reset_for_start(
                    WavePrefs {
                        mood: WaveMood::Nocturnal,
                        ..Default::default()
                    },
                    WaveAnchor::None,
                );
                let batch = generate_batch(&mut session, &snap, &EnrichmentGraph::default(), 23, 1, seed);
                if batch[0].path == Path::new("bangarang.mp3") {
                    banger_first += 1;
                }
            }
            assert_eq!(
                banger_first, 0,
                "dubstep banger picked first in Nocturnal (with_acoustics={with_acoustics})"
            );
        }
    }

    #[ignore]
    #[test]
    fn specimen_library_benchmark() {
        let Some(dir) = std::env::var_os("KYOAME_SPECIMEN_DIR").map(PathBuf::from) else {
            println!("KYOAME_SPECIMEN_DIR not set, skipping specimen benchmark");
            return;
        };
        assert!(dir.is_dir(), "specimen dir missing: {}", dir.display());

        // Collect up to 12 real audio files across supported extensions
        let mut files: Vec<PathBuf> = Vec::new();
        let mut stack = vec![dir.clone()];
        while let Some(cur) = stack.pop() {
            if let Ok(entries) = std::fs::read_dir(&cur) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        stack.push(path);
                    } else if crate::library::supported_audio(&path) {
                        files.push(path);
                    }
                }
            }
        }
        files.sort();
        let total_files = files.len();

        // Pick a spread of up to 12 tracks (covering diverse formats/positions)
        let sample_count = files.len().min(12);
        let mut sample_paths = Vec::with_capacity(sample_count);
        if let Some(step) = files.len().checked_div(sample_count).map(|s| s.max(1)) {
            for i in 0..sample_count {
                sample_paths.push(files[(i * step).min(files.len() - 1)].clone());
            }
        }

        // Read metadata tags via lofty for sampled tracks
        use lofty::{file::TaggedFileExt, probe::Probe, tag::Accessor};
        let mut tracks = Vec::new();
        let mut lib_artists = HashSet::new();
        let t_ac = std::time::Instant::now();
        let mut ac_ok = 0usize;
        for path in &sample_paths {
            let (mut title, mut artist, mut album, mut genre) = (
                crate::library::title_from_path(path).into_owned(),
                None,
                None,
                None,
            );
            if let Ok(probe) = Probe::open(path)
                && let Ok(guessed) = probe.guess_file_type()
                && let Ok(tagged) = guessed.read()
                && let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag())
            {
                if let Some(t) = tag.title().filter(|s| !s.trim().is_empty()) {
                    title = t.into_owned();
                }
                artist = tag.artist().map(|s| s.into_owned());
                album = tag.album().map(|s| s.into_owned());
                genre = tag.genre().map(|s| s.into_owned());
            }
            if let Some(a) = &artist {
                lib_artists.insert(enrichment::norm_key(a));
            }
            let ac = acoustics::extract_file(path, || false)
                .ok()
                .flatten();
            if ac.is_some() {
                ac_ok += 1;
            }
            tracks.push(Track {
                path: path.clone(),
                title,
                artist,
                album,
                genre,
                acoustics: ac,
                ..Track::default()
            });
        }
        let ac_ms = t_ac.elapsed().as_millis();
        println!(
            "Specimen audio files: {total_files}, sampled: {sample_count}, acoustics ok: {ac_ok}/{sample_count} in {ac_ms} ms ({:.1} ms/track)",
            if sample_count > 0 { ac_ms as f64 / sample_count as f64 } else { 0.0 }
        );

        let t_db = std::time::Instant::now();
        let graph = enrichment::load_from_folders(std::slice::from_ref(&dir), &lib_artists);
        println!(
            "Specimen metadata.db: loaded_dbs={} tagged_tracks={} similar_artists={} similar_tracks={} in {} ms",
            graph.loaded_dbs,
            graph.tagged_tracks,
            graph.similar_artist_links,
            graph.similar_track_links,
            t_db.elapsed().as_millis()
        );

        let snap = Snapshot::new(tracks, vec![dir], Default::default(), Default::default());
        for mood in [WaveMood::Calm, WaveMood::Energetic, WaveMood::Nocturnal, WaveMood::Bright] {
            let mut session = WaveSession::default();
            session.reset_for_start(
                WavePrefs {
                    mood,
                    ..Default::default()
                },
                WaveAnchor::None,
            );
            let batch = generate_batch(&mut session, &snap, &graph, 20, 3, 42);
            let picks: Vec<String> = batch
                .iter()
                .map(|p| format!("{} ({})", crate::library::title_from_path(&p.path), p.reason))
                .collect();
            println!("Mood {:?}: {}", mood, picks.join(" | "));
            assert!(!batch.is_empty());
        }
    }
}
