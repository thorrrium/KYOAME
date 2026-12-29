#!/usr/bin/env python3
"""Enrich local audio library metadata via a free multi-source cascade (0 ₽, no mandatory keys).

Sources (all free, no mandatory API keys; Last.fm removed after Dec 2026 Pro paywall):
  1. Deezer Public API       — track/album genres, release date, HD covers (1000×1000), related artists
  2. VocaDB                  — weighted niche tags, dates, covers (Vocaloid / UTAU / SynthV / doujin)
  3. UtaiteDB                — weighted niche tags, dates, covers (Utaite / VTubers / JP covers)
  4. TouhouDB                — weighted niche tags, dates, covers (Touhou arrangements / doujin)
  5. MusicBrainz             — recording/artist MBIDs, weighted genres & tags, earliest release date
  6. ListenBrainz            — recording/release-group/artist tags, similar artists & recordings
  7. Cover Art Archive       — release cover fallback via MusicBrainz MBID
  8. iTunes Search API       — fallback genre, release date, 600×600 cover art
  9. Wikidata (SPARQL/API)   — artist genre (P136) fallback via MBID / QID / search
 10. Discogs (optional)      — deep underground styles/genres/year/cover (only if DISCOGS_TOKEN is set)

Stores full weighted tags, IDs, cover URLs, and similar artists/tracks in SQLite
(default: <music-dir>/metadata.db) for future recommendations ("Моя волна").
Optionally writes base tags (date, genre, embedded cover art) into audio files via mutagen.

Dependencies:
  - Python 3.10+ stdlib only for --dry-run / --no-write-tags / --init-db-only / --stats
  - Optional (required only to write tags into audio files): pip install mutagen

Examples:
  # Initialize database only (offline check):
  python tools/enrich-metadata.py --init-db-only

  # Test on 25 diverse niche artists without touching audio files:
  python tools/library/enrich-metadata.py --music-dir F:\\musiclist --db local-data\\metadata-test.db --dry-run --sample-diverse --limit 25

  # Full SQLite-only enrichment (resumable with Ctrl+C):
  python tools/enrich-metadata.py --music-dir F:\\musiclist --no-write-tags

  # Full enrichment + embed missing date/genre/cover tags (requires mutagen):
  python tools/enrich-metadata.py --music-dir F:\\musiclist
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import io
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from collections import Counter
from concurrent.futures import ThreadPoolExecutor, as_completed
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

USER_AGENT = "KYOAME-MetadataEnricher/2.0 (https://github.com/local/kyoame)"

DEEZER_API = "https://api.deezer.com"
VOCADB_API = "https://vocadb.net/api"
UTAITEDB_API = "https://utaitedb.net/api"
TOUHOUDB_API = "https://touhoudb.com/api"
MB_API = "https://musicbrainz.org/ws/2"
LB_API = "https://api.listenbrainz.org/1"
LB_LABS_API = "https://labs.api.listenbrainz.org"
CAA_URL = "https://coverartarchive.org/release"
ITUNES_API = "https://itunes.apple.com/search"
WIKIDATA_API = "https://www.wikidata.org/w/api.php"
WIKIDATA_SPARQL = "https://query.wikidata.org/sparql"
DISCOGS_API = "https://api.discogs.com"

LB_SIM_ARTISTS_ALGO = (
    "session_based_days_7500_session_300_contribution_5_threshold_10_limit_100_filter_True_skip_30"
)
LB_SIM_RECORDINGS_ALGO = (
    "session_based_days_7500_session_300_contribution_5_threshold_15_limit_50_skip_30_top_n_listeners_1000"
)

SUPPORTED_EXTS = {".opus", ".flac", ".mp3", ".m4a", ".ogg", ".oga"}

ALL_SOURCES = (
    "deezer",
    "vocadb",
    "utaitedb",
    "touhoudb",
    "musicbrainz",
    "listenbrainz",
    "caa",
    "itunes",
    "wikidata",
    "discogs",
)

# Generic non-genre community tags to skip when choosing the primary embedded `genre`.
NOISE_TAGS = {
    "seen live", "favorites", "favourite", "favourites", "favorite", "my favorite",
    "my favorites", "loved", "awesome", "beautiful", "cool", "best", "good",
    "amazing", "great", "epic", "classic", "recommended", "to listen", "check out",
    "under 2000 listeners", "all", "tracks", "albums", "music", "songs", "spotify",
    "youtube", "soundcloud", "owned", "vinyl", "cd", "digital", "download",
    "heard on pandora", "fip", "discover", "playlist", "listen later", "cover",
    "english", "japanese", "russian", "german", "french", "korean", "chinese",
    "female vocalists", "male vocalists", "vocalists", "official", "lyric video",
    "music video", "single", "ep", "album", "ost", "free", "bandcamp",
    "indie", "unknown", "misc", "other", "audio", "remaster", "remastered",
    "live", "acoustic version", "original", "version", "remix", "instrumental",
    "nico nico douga", "niconico", "nnd", "youtube reprint", "bilibili", "mv",
    "pv", "hand-drawn pv", "3d pv", "mmd", "project diva", "project sekai",
    "sekai", "colorful stage", "short version", "full version", "game size",
    "tv size", "human vocalist", "utau", "synthv", "synthesizer v", "cevio",
    "hall of fame", "hall of legend", "legendary", "mythical", "original song",
    "arranged", "arrangement", "explicit", "clean", "lyrics", "subbed",
    "covers", "russian covers", "image song", "sport", "kids",
    "한국어", "日本語", "プロセカ", "学園アイドルマスター", "神椿市協奏中。", "夜好性", "伝説のrinマスター",
}

# Canonical aliases for localized / noisy / inconsistent genre labels.
GENRE_ALIASES: dict[str, str] = {
    "aziatische muziek": "Asian Music",
    "klassiek": "Classical",
    "films/games": "Soundtrack",
    "soundtracks": "Soundtrack",
    "pop music": "Pop",
    "rock music": "Rock",
    "панк-рок": "Punk Rock",
    "drum n bass": "Drum and Bass",
    "drum and bass": "Drum and Bass",
    "j-pop": "J-Pop",
    "j-rock": "J-Rock",
    "dance-pop": "Dance-Pop",
    "synth-pop": "Synth-Pop",
    "rap/hip hop": "Hip-Hop",
    "hip hop": "Hip-Hop",
    "indie rock/rock pop": "Indie Rock",
    "electro pop/electro rock": "Electropop",
    "indie pop/folk": "Indie Folk",
    "chanson in russian": "Russian Chanson",
    "chanson française": "Chanson",
    "chill out/trip-hop/lounge": "Trip-Hop",
}

# VocaDB / UtaiteDB / TouhouDB categories that are NOT genres.
VOCADB_SKIP_CATEGORIES = {
    "jobs", "site types", "distribution", "copyrights", "lyrics", "vocalists",
    "animation", "sources", "subjective", "events", "software", "other",
}

# Ultra-broad genres get a lower multiplier when more specific subgenres exist.
BROAD_GENRES = {
    "pop", "rock", "electronic", "alternative", "metal", "music", "asian music",
    "world", "soundtrack", "singer/songwriter", "anime", "films/games", "games",
    "film", "film scores", "stage & screen", "video game", "j-pop", "j-rock", "russian",
    "vocaloid", "utaite", "doujin", "japanese", "indie rock", "pop/rock",
    "virtual youtuber", "vtuber",
}

# Source weight boosts for pick_primary_genre.
SOURCE_BOOST = {
    "discogs_style": 1.45,
    "discogs_genre": 1.05,
    "vocadb_song": 1.35,
    "utaitedb_song": 1.35,
    "touhoudb_song": 1.35,
    "musicbrainz_recording": 1.30,
    "listenbrainz_recording": 1.30,
    "listenbrainz_rg": 1.25,
    "vocadb_artist": 1.15,
    "utaitedb_artist": 1.15,
    "touhoudb_artist": 1.15,
    "musicbrainz_artist": 1.15,
    "listenbrainz_artist": 1.10,
    "wikidata": 1.05,
    "deezer": 1.00,
    "itunes": 0.90,
}

# Priority artists for --sample-diverse so tests reflect the user's real niche library.
DIVERSE_SAMPLE_ARTISTS = [
    "Utsu-P",
    "Chikoi The Maid",
    "FalKKonE",
    "Sati Akura",
    "plenka",
    "Futakuchi Mana",
    "Ado",
    "HOYO-MiX",
    "КИНО",
    "Astrophysics",
    "RADIO TAPOK",
    "Onsa Media",
    "Rammstein",
    "Mori Calliope",
    "Tardigrade Inferno",
    "Любэ",
    "Арктида",
    "Plamenev",
    "Alexey Omelchuk",
    "SayMaxWell",
    "Itai The Maid",
    "Lastraveler",
    "Mili",
    "YOASOBI",
    "Carpenter Brut",
]

VOCADB_CUES = (
    "miku", "teto", "rin", "len", "luka", "gumi", "kaito", "meiko", "kafu",
    "ia ", "vflower", "flower", "utau", "vocaloid", "synthv", "synthesizer v",
    "utaite", "hololive", "nijisanji", "vtuber", "cover", "ver.", "version",
    "ado", "yoasobi", "mili", "utsu-p", "deco*27", "pinocchiop", "maretu",
    "kikuo", "inabakumori", "kanaria", "syudou", "giga", "nuyuri", "wowaka",
    "sati akura", "futakuchi", "flavor foley", "mori calliope", "will stetson",
    "onsa media", "suisei", "gawr gura", "eve", "kenshi yonezu", "mafumafu",
    "soraru", "nqrse", "miyashita yuu", "reol", "zutomayo", "yorushika",
    "kasane", "hatsune", "kagamine", "megurine", "kamui", "kaai yuki",
    "project sekai", "vocal", "ost", "anime",
)

TOUHOU_CUES = (
    "touhou", "東方", "bad apple", "zun", "iosys", "demetori", "akatsuki",
    "foreground eclipse", "falkkone", "alstroemeria", "yonder voice",
    "shibayan", "diao ye zong", "stack", "eastnewsound", "sound holic",
    "cool&create", "beatmario", "tamaonsen", "unlucky morpheus", "undead corporation",
    "imperial circus", "richaadeb", "night of nights", "flowering night",
    "cirno", "reimu", "marisa", "flandre", "sakuya", "remilia",
)

WIKIDATA_MUSIC_HINTS = (
    "band", "singer", "musician", "composer", "rapper", "dj", "producer",
    "songwriter", "group", "rock", "metal", "pop", "electronic", "vocalist",
    "artist", "record", "music", "duo", "trio", "quartet", "project",
    "певец", "певица", "группа", "музыкант", "композитор", "рэпер", "диджей",
    "исполнитель", "проект", "коллектив", "рок", "метал", "поп",
)

CJK_RE = re.compile(r"[\u3040-\u30ff\u3400-\u4dbf\u4e00-\u9fff\uac00-\ud7af]")
CYRILLIC_RE = re.compile(r"[\u0400-\u04ff]")
YEAR_RE = re.compile(r"\b(\d{4}(?:-\d{2}(?:-\d{2})?)?)\b")
QID_RE = re.compile(r"(Q\d+)\b")

TRAILING_ID_RE = re.compile(
    r"\s*\[(?:youtube|yandex|soundcloud|vk|spotify)-[A-Za-z0-9_\-]+\]\s*$"
    r"|\s*\[[A-Za-z0-9_\-]{10,12}\]\s*$",
    re.IGNORECASE,
)

TITLE_JUNK_RE = re.compile(
    r"\s*[\(\[]\s*(?:"
    r"official\s+(?:music\s+)?video|official\s+audio|official\s+lyric(?:s)?\s+video|"
    r"official\s+visualizer|lyric(?:s)?\s+video|music\s+video|audio(?:\s+only)?|"
    r"visualizer|amv|mv|pv|hd|hq|4k|1080p|full\s+ver(?:sion|\.)?|short\s+ver(?:sion|\.)?|"
    r"tv\s+size|game\s+size|sub(?:bed|\.)?|eng(?:lish)?\s+sub(?:s)?|rus(?:sian)?\s+sub(?:s)?|"
    r"remaster(?:ed)?(?:\s+\d{4})?|explicit|clean"
    r")\s*[\)\]]",
    re.IGNORECASE,
)

NON_WORD_RE = re.compile(r"[^\w]+", re.UNICODE)


def now_iso() -> str:
    return datetime.now(timezone.utc).replace(microsecond=0).isoformat()


def norm_key(text: str) -> str:
    return " ".join(re.sub(r"\s+", " ", (text or "").strip().lower()).split())


def norm_tokens(text: str) -> set[str]:
    cleaned = NON_WORD_RE.sub(" ", (text or "").lower()).strip()
    return {tok for tok in cleaned.split() if len(tok) >= 1}


def text_similarity(a: str, b: str) -> float:
    ta, tb = norm_tokens(a), norm_tokens(b)
    if not ta or not tb:
        return 0.0
    if ta == tb:
        return 1.0
    inter = len(ta & tb)
    if inter == 0:
        # Substring fallback for CJK without spaces.
        na = NON_WORD_RE.sub("", (a or "").lower())
        nb = NON_WORD_RE.sub("", (b or "").lower())
        if na and nb and (na in nb or nb in na):
            return 0.78
        return 0.0
    jaccard = inter / len(ta | tb)
    recall = inter / min(len(ta), len(tb))
    return max(jaccard, recall * 0.85)


def extract_date(value: str | None) -> str | None:
    if not value:
        return None
    m = YEAR_RE.search(str(value))
    if not m:
        return None
    d = m.group(1)
    try:
        year = int(d[:4])
        if 1900 <= year <= 2030:
            return d
    except ValueError:
        pass
    return None


def guess_artist_title(path: Path) -> tuple[str, str]:
    stem = TRAILING_ID_RE.sub("", path.stem).strip()
    for sep in (" — ", " – ", " - "):
        if sep in stem:
            left, right = stem.split(sep, 1)
            return left.strip(), right.strip()
    return "", stem.strip()


def clean_artist_variants(artist: str) -> list[str]:
    """Produce deduplicated artist query variants (full clean, primary, latin, CJK)."""
    raw = (artist or "").strip()
    if not raw:
        return []
    raw = re.sub(r"\s*[-–—]\s*Topic\s*$", "", raw, flags=re.IGNORECASE).strip()
    raw = re.sub(r"\s+", " ", raw)

    candidates: list[str] = []
    # Split off featured / collab artists for primary lookup.
    primary = re.split(
        r"\s*(?:,|&|\bfeat\.?\b|\bft\.?\b|\bfeaturing\b|×|\s+x\s+|;)\s*",
        raw,
        maxsplit=1,
        flags=re.IGNORECASE,
    )[0].strip()

    for base in (primary, raw):
        if base and base not in candidates:
            candidates.append(base)
        # Bilingual split like "二口魔菜 Futakuchi Mana" -> CJK part & Latin part.
        if CJK_RE.search(base) and re.search(r"[A-Za-z]{2,}", base):
            latin = re.sub(r"[\u3040-\u30ff\u3400-\u4dbf\u4e00-\u9fff\uac00-\ud7af]+", " ", base)
            latin = re.sub(r"\s+", " ", latin).strip(" -–—/()[]")
            cjk = re.sub(r"[A-Za-z0-9'’\.]+", " ", base)
            cjk = re.sub(r"\s+", " ", cjk).strip(" -–—/()[]")
            if latin and len(latin) >= 2 and latin not in candidates:
                candidates.append(latin)
            if cjk and len(cjk) >= 1 and cjk not in candidates:
                candidates.append(cjk)

    # Also strip trailing parenthetical annotations like "(ru)".
    extra: list[str] = []
    for c in candidates:
        stripped = re.sub(r"\s*\([^)]*\)\s*$", "", c).strip()
        if stripped and stripped not in candidates and stripped not in extra:
            extra.append(stripped)
    candidates.extend(extra)
    return [c for c in candidates if c]


def clean_title_for_query(title: str, artist: str = "") -> str:
    """Clean YouTube/hash clutter from title for API search only."""
    t = (title or "").strip()
    if not t:
        return ""
    t = TRAILING_ID_RE.sub("", t).strip()
    # Repeatedly strip trailing/inline junk brackets.
    prev = None
    while prev != t:
        prev = t
        t = TITLE_JUNK_RE.sub("", t).strip()
    # Strip leading redundant "<artist> - " or "<artist> — ".
    for variant in clean_artist_variants(artist):
        if len(variant) < 2:
            continue
        pat = re.compile(rf"^\s*{re.escape(variant)}\s*[-–—:]\s*", re.IGNORECASE)
        m = pat.match(t)
        if m and len(t) - m.end() >= 2:
            t = t[m.end():].strip()
            break
    # Clean leftover quotes/whitespace.
    t = re.sub(r"\s+", " ", t).strip(" -–—")
    return t or (title or "").strip()


def has_vocadb_cues(artist: str, title: str) -> bool:
    blob = f"{artist} {title}".lower()
    if CJK_RE.search(blob):
        return True
    if re.search(r"(?:^|[\s_\-])[\w]+-p(?:\s|$|,)", blob):
        return True
    return any(cue in blob for cue in VOCADB_CUES)


def has_touhou_cues(artist: str, title: str) -> bool:
    blob = f"{artist} {title}".lower()
    return any(cue in blob for cue in TOUHOU_CUES)


def should_query_vocadb(artist: str, title: str, tags_count: int, has_cover: bool, has_date: bool) -> bool:
    if has_vocadb_cues(artist, title):
        return True
    # Cascade fallback when earlier sources are sparse.
    return tags_count < 2 or not has_cover or not has_date


def should_query_touhoudb(artist: str, title: str, tags_count: int) -> bool:
    if has_touhou_cues(artist, title):
        return True
    return tags_count < 1


def pick_primary_genre(weighted_tags: list[tuple[str, int, str, str]]) -> str | None:
    """Pick the best specific genre from (tag, weight, source, category) tuples."""
    ranked: dict[str, float] = {}
    display: dict[str, str] = {}
    for tag, weight, source, category in weighted_tags:
        clean = (tag or "").strip()
        if not clean or len(clean) < 2:
            continue
        # Skip CJK/Hangul tags for the embedded primary GENRE (kept intact in track_tags).
        if CJK_RE.search(clean):
            continue
        low_raw = clean.lower()
        cat_low = (category or "").strip().lower()
        if low_raw in NOISE_TAGS:
            continue
        if cat_low and cat_low in VOCADB_SKIP_CATEGORIES:
            continue
        if re.fullmatch(r"[\d\s\-_/]+", low_raw):
            continue
        # Canonicalize aliases (e.g. Dutch Deezer labels, inconsistent casing/slashes).
        aliased = GENRE_ALIASES.get(low_raw)
        if aliased is not None:
            clean = aliased
            low = aliased.lower()
            if low in NOISE_TAGS:
                continue
        else:
            low = low_raw
        boost = SOURCE_BOOST.get(source, 0.9)
        if cat_low == "genres":
            boost *= 1.35
        elif cat_low in ("themes", "moods", "subgenres"):
            boost *= 0.85
        # Soft-dampen ultra-broad tags so e.g. Industrial Metal / Witch House wins over plain Rock/Electronic.
        if low in BROAD_GENRES:
            boost *= 0.45
        # Favor multi-word specific genres slightly over generic 1-word buckets when tied.
        specificity = 1.12 if (" " in low or "-" in low) and len(low) <= 32 else 1.0
        score = max(1, min(int(weight or 1), 100)) * boost * specificity
        ranked[low] = ranked.get(low, 0.0) + score
        if low not in display:
            display[low] = aliased if aliased is not None else (clean.title() if clean.islower() else clean)

    if not ranked:
        return None
    best_low = max(ranked.items(), key=lambda kv: kv[1])[0]
    return display[best_low]


# ---------------------------------------------------------------------------
# SQLite storage
# ---------------------------------------------------------------------------

SCHEMA_SQL = """
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS tracks (
    path TEXT PRIMARY KEY,
    artist TEXT,
    title TEXT,
    album TEXT,
    duration REAL,
    date TEXT,
    genre TEXT,
    mbid_recording TEXT,
    mbid_release TEXT,
    mbid_artist TEXT,
    deezer_track_id INTEGER,
    deezer_artist_id INTEGER,
    vocadb_song_id INTEGER,
    cover_url TEXT,
    cover_mime TEXT,
    cover_source TEXT,
    cover_embedded INTEGER NOT NULL DEFAULT 0,
    sources_done_json TEXT NOT NULL DEFAULT '[]',
    tags_written INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT,
    error TEXT
);

CREATE TABLE IF NOT EXISTS track_tags (
    track_path TEXT NOT NULL,
    tag TEXT NOT NULL,
    weight INTEGER NOT NULL,
    source TEXT NOT NULL,
    category TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (track_path, tag, source),
    FOREIGN KEY (track_path) REFERENCES tracks(path) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS similar_artists (
    artist TEXT NOT NULL,
    similar_artist TEXT NOT NULL,
    source TEXT NOT NULL,
    match_score REAL NOT NULL,
    mbid TEXT,
    updated_at TEXT,
    PRIMARY KEY (artist, similar_artist, source)
);

CREATE TABLE IF NOT EXISTS similar_tracks (
    track_path TEXT NOT NULL,
    similar_artist TEXT NOT NULL,
    similar_title TEXT NOT NULL,
    source TEXT NOT NULL,
    match_score REAL NOT NULL,
    PRIMARY KEY (track_path, similar_artist, similar_title, source),
    FOREIGN KEY (track_path) REFERENCES tracks(path) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS artists_cache (
    artist_key TEXT NOT NULL,
    source TEXT NOT NULL,
    artist_name TEXT,
    payload_json TEXT,
    updated_at TEXT,
    PRIMARY KEY (artist_key, source)
);

CREATE TABLE IF NOT EXISTS albums_cache (
    cache_key TEXT PRIMARY KEY,
    payload_json TEXT,
    updated_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_track_tags_tag ON track_tags(tag);
CREATE INDEX IF NOT EXISTS idx_similar_artists_score ON similar_artists(artist, match_score DESC);
"""


def open_db(db_path: Path) -> sqlite3.Connection:
    db_path.parent.mkdir(parents=True, exist_ok=True)
    conn = sqlite3.connect(str(db_path), timeout=30.0, check_same_thread=False)
    conn.row_factory = sqlite3.Row
    conn.execute("PRAGMA busy_timeout = 30000;")
    conn.execute("PRAGMA synchronous = NORMAL;")
    conn.executescript(SCHEMA_SQL)
    conn.commit()
    return conn


def get_artist_cache(conn: sqlite3.Connection, artist_key: str, source: str) -> Any | None:
    row = conn.execute(
        "SELECT payload_json FROM artists_cache WHERE artist_key = ? AND source = ?",
        (artist_key, source),
    ).fetchone()
    if not row:
        return None
    try:
        return json.loads(row["payload_json"] or "null")
    except json.JSONDecodeError:
        return None


def set_artist_cache(
    conn: sqlite3.Connection,
    artist_key: str,
    source: str,
    artist_name: str,
    payload: Any,
) -> None:
    conn.execute(
        """
        INSERT INTO artists_cache(artist_key, source, artist_name, payload_json, updated_at)
        VALUES (?, ?, ?, ?, ?)
        ON CONFLICT(artist_key, source) DO UPDATE SET
          artist_name = excluded.artist_name,
          payload_json = excluded.payload_json,
          updated_at = excluded.updated_at
        """,
        (artist_key, source, artist_name, json.dumps(payload, ensure_ascii=False), now_iso()),
    )


def get_album_cache(conn: sqlite3.Connection, cache_key: str) -> Any | None:
    row = conn.execute("SELECT payload_json FROM albums_cache WHERE cache_key = ?", (cache_key,)).fetchone()
    if not row:
        return None
    try:
        return json.loads(row["payload_json"] or "null")
    except json.JSONDecodeError:
        return None


def set_album_cache(conn: sqlite3.Connection, cache_key: str, payload: Any) -> None:
    conn.execute(
        """
        INSERT INTO albums_cache(cache_key, payload_json, updated_at)
        VALUES (?, ?, ?)
        ON CONFLICT(cache_key) DO UPDATE SET
          payload_json = excluded.payload_json,
          updated_at = excluded.updated_at
        """,
        (cache_key, json.dumps(payload, ensure_ascii=False), now_iso()),
    )


def store_similar_artists(
    conn: sqlite3.Connection,
    artist: str,
    source: str,
    items: list[tuple[str, float, str | None]],
) -> None:
    ts = now_iso()
    for sim_name, score, mbid in items:
        sim_clean = (sim_name or "").strip()
        if not sim_clean:
            continue
        conn.execute(
            """
            INSERT INTO similar_artists(artist, similar_artist, source, match_score, mbid, updated_at)
            VALUES (?, ?, ?, ?, ?, ?)
            ON CONFLICT(artist, similar_artist, source) DO UPDATE SET
              match_score = excluded.match_score,
              mbid = COALESCE(excluded.mbid, similar_artists.mbid),
              updated_at = excluded.updated_at
            """,
            (artist, sim_clean, source, float(score), mbid, ts),
        )


# ---------------------------------------------------------------------------
# HTTP helpers with rate limiting & retry
# ---------------------------------------------------------------------------

class RateLimiter:
    """Thread-safe slot-reserving rate limiter that sleeps outside the lock."""

    def __init__(self, min_interval_sec: float) -> None:
        self.min_interval = min_interval_sec
        self._lock = threading.Lock()
        self._next_at = 0.0

    def wait(self) -> None:
        with self._lock:
            now = time.monotonic()
            scheduled = max(now, self._next_at)
            self._next_at = scheduled + self.min_interval
        delay = scheduled - now
        if delay > 0:
            time.sleep(delay)


def http_request(
    url: str,
    limiter: RateLimiter | None = None,
    *,
    method: str = "GET",
    json_body: Any | None = None,
    extra_headers: dict[str, str] | None = None,
    timeout: float = 18.0,
    retries: int = 2,
    accept: str = "application/json",
) -> tuple[bytes | None, str | None, int]:
    """Return (body_bytes, content_type, http_status)."""
    headers = {"User-Agent": USER_AGENT, "Accept": accept}
    data: bytes | None = None
    if json_body is not None:
        data = json.dumps(json_body).encode("utf-8")
        headers["Content-Type"] = "application/json"
    if extra_headers:
        headers.update(extra_headers)

    for attempt in range(retries + 1):
        if limiter:
            limiter.wait()
        req = urllib.request.Request(url, data=data, headers=headers, method=method)
        try:
            with urllib.request.urlopen(req, timeout=timeout) as resp:
                return resp.read(), resp.headers.get_content_type(), resp.status
        except urllib.error.HTTPError as err:
            if err.code in (400, 401, 403, 404):
                return None, None, err.code
            if err.code in (429, 500, 502, 503, 504) and attempt < retries:
                backoff = 2.5 * (attempt + 1)
                if err.code == 429:
                    backoff = 4.0 * (attempt + 1)
                retry_after = err.headers.get("Retry-After") if err.headers else None
                if retry_after:
                    try:
                        backoff = max(backoff, min(float(retry_after), 15.0))
                    except ValueError:
                        pass
                time.sleep(backoff)
                continue
            return None, None, err.code
        except (urllib.error.URLError, TimeoutError, OSError):
            if attempt < retries:
                time.sleep(1.5 * (attempt + 1))
                continue
            return None, None, 0
    return None, None, 0


def http_get_json(
    url: str,
    limiter: RateLimiter,
    *,
    extra_headers: dict[str, str] | None = None,
    timeout: float = 18.0,
) -> tuple[Any | None, int]:
    body, _, status = http_request(
        url, limiter=limiter, extra_headers=extra_headers, timeout=timeout, accept="application/json"
    )
    if not body:
        return None, status
    try:
        return json.loads(body.decode("utf-8")), status
    except (UnicodeDecodeError, json.JSONDecodeError):
        return None, status


def http_post_json(
    url: str,
    limiter: RateLimiter,
    payload: Any,
    *,
    timeout: float = 18.0,
) -> tuple[Any | None, int]:
    body, _, status = http_request(
        url, limiter=limiter, method="POST", json_body=payload, timeout=timeout, accept="application/json"
    )
    if not body:
        return None, status
    try:
        return json.loads(body.decode("utf-8")), status
    except (UnicodeDecodeError, json.JSONDecodeError):
        return None, status


def download_image(url: str, limiter: RateLimiter) -> tuple[bytes | None, str | None]:
    body, ctype, status = http_request(
        url, limiter=limiter, timeout=25.0, accept="image/jpeg,image/png,image/webp,*/*"
    )
    if not body or status != 200 or len(body) < 1024:
        return None, None
    if body.startswith(b"\x89PNG"):
        mime = "image/png"
    elif body.startswith(b"\xff\xd8\xff"):
        mime = "image/jpeg"
    elif ctype in ("image/jpeg", "image/png"):
        mime = ctype
    else:
        return None, None
    return body, mime


# ---------------------------------------------------------------------------
# API Clients (free cascade)
# ---------------------------------------------------------------------------

class DeezerClient:
    def __init__(self) -> None:
        self.limiter = RateLimiter(0.22)

    def search_track(
        self, artist_variants: list[str], title: str, duration_sec: float | None
    ) -> dict[str, Any] | None:
        primary = artist_variants[0] if artist_variants else ""
        q = f"{primary} {title}".strip() if primary else title.strip()
        if not q:
            return None
        url = f"{DEEZER_API}/search?{urllib.parse.urlencode({'q': q, 'limit': 8})}"
        data, _ = http_get_json(url, self.limiter)
        items = (data or {}).get("data") or []
        if not items and len(artist_variants) > 1:
            # Try latin/CJK alternate variant.
            q2 = f"{artist_variants[1]} {title}".strip()
            url2 = f"{DEEZER_API}/search?{urllib.parse.urlencode({'q': q2, 'limit': 8})}"
            data2, _ = http_get_json(url2, self.limiter)
            items = (data2 or {}).get("data") or []
        if not items:
            return None

        best: dict[str, Any] | None = None
        best_score = 0.0
        for item in items:
            it_title = item.get("title") or item.get("title_short") or ""
            it_artist = ((item.get("artist") or {}).get("name") or "")
            t_sim = max(
                text_similarity(title, it_title),
                text_similarity(title, item.get("title_short") or ""),
            )
            a_sim = max((text_similarity(v, it_artist) for v in artist_variants), default=0.0) if artist_variants else 0.5
            score = t_sim * 0.55 + a_sim * 0.45
            dur = item.get("duration")
            if duration_sec and duration_sec > 0 and isinstance(dur, (int, float)) and dur > 0:
                diff = abs(float(dur) - duration_sec)
                if diff <= 8.0:
                    score += 0.14
                elif diff <= 20.0:
                    score += 0.04
                elif diff > 45.0:
                    score -= 0.30
            if score > best_score and t_sim >= 0.45 and (not artist_variants or a_sim >= 0.35):
                best_score = score
                best = item

        if not best or best_score < 0.62:
            return None
        album = best.get("album") or {}
        artist = best.get("artist") or {}
        return {
            "track_id": best.get("id"),
            "artist_id": artist.get("id"),
            "artist_name": artist.get("name"),
            "album_id": album.get("id"),
            "album_cover": album.get("cover_xl") or album.get("cover_big") or album.get("cover_medium"),
        }

    def search_artist(self, artist_variants: list[str]) -> dict[str, Any] | None:
        for variant in artist_variants[:2]:
            url = f"{DEEZER_API}/search/artist?{urllib.parse.urlencode({'q': variant, 'limit': 5})}"
            data, _ = http_get_json(url, self.limiter)
            for item in (data or {}).get("data") or []:
                name = item.get("name") or ""
                if text_similarity(variant, name) >= 0.72:
                    return {"id": item.get("id"), "name": name}
        return None

    def get_album(self, album_id: int) -> dict[str, Any] | None:
        url = f"{DEEZER_API}/album/{album_id}"
        data, _ = http_get_json(url, self.limiter)
        if not isinstance(data, dict) or data.get("error"):
            return None
        genres = [
            (g.get("name") or "").strip()
            for g in ((data.get("genres") or {}).get("data") or [])
            if (g.get("name") or "").strip()
        ]
        cover_url = data.get("cover_xl") or data.get("cover_big") or data.get("cover_medium")
        return {
            "release_date": extract_date(data.get("release_date")),
            "genres": genres,
            "cover_url": cover_url,
            "title": data.get("title"),
        }

    def get_related_artists(self, artist_id: int, limit: int = 15) -> list[tuple[str, float, str | None]]:
        url = f"{DEEZER_API}/artist/{artist_id}/related?limit={limit}"
        data, _ = http_get_json(url, self.limiter)
        items = (data or {}).get("data") or []
        out: list[tuple[str, float, str | None]] = []
        n = max(len(items), 1)
        for idx, item in enumerate(items[:limit]):
            name = (item.get("name") or "").strip()
            if name:
                # Deezer doesn't give similarity floats; assign descending rank 0.95..0.35.
                score = round(0.95 - (0.60 * idx / max(n - 1, 1)), 3)
                out.append((name, score, None))
        return out


class VocaDbFamilyClient:
    """Client for VocaDB, UtaiteDB, and TouhouDB (identical REST API)."""

    def __init__(self, source_name: str, base_url: str, min_interval: float = 0.35) -> None:
        self.source_name = source_name
        self.base_url = base_url.rstrip("/")
        self.limiter = RateLimiter(min_interval)

    def _matches_artist(self, item: dict[str, Any], artist_variants: list[str]) -> bool:
        if not artist_variants:
            return True
        pool: list[str] = []
        artist_str = item.get("artistString") or ""
        if artist_str:
            pool.append(artist_str)
        for part in item.get("artists") or []:
            if isinstance(part, dict):
                if part.get("name"):
                    pool.append(str(part["name"]))
                inner = part.get("artist") or {}
                if isinstance(inner, dict):
                    if inner.get("name"):
                        pool.append(str(inner["name"]))
                    if inner.get("additionalNames"):
                        pool.extend(x.strip() for x in str(inner["additionalNames"]).split(",") if x.strip())
        if item.get("name"):
            pool.append(str(item["name"]))
        if item.get("defaultName"):
            pool.append(str(item["defaultName"]))
        if item.get("additionalNames"):
            pool.extend(x.strip() for x in str(item["additionalNames"]).split(",") if x.strip())

        for variant in artist_variants:
            v_low = variant.lower()
            for candidate in pool:
                c_low = candidate.lower()
                if v_low in c_low or text_similarity(variant, candidate) >= 0.65:
                    return True
        return False

    def _extract_tags(self, item: dict[str, Any]) -> list[tuple[str, int, str]]:
        out: list[tuple[str, int, str]] = []
        for entry in item.get("tags") or []:
            tag_obj = entry.get("tag") or {}
            name = (tag_obj.get("name") or "").strip()
            cat = (tag_obj.get("categoryName") or "").strip()
            try:
                count = int(entry.get("count") or 1)
            except (TypeError, ValueError):
                count = 1
            if name and count > 0 and cat.lower() not in VOCADB_SKIP_CATEGORIES:
                out.append((name, count, cat))
        return out

    def _extract_date(self, item: dict[str, Any]) -> str | None:
        dates: list[str] = []
        for alb in item.get("albums") or []:
            rd = alb.get("releaseDate") or {}
            y = rd.get("year")
            if isinstance(y, int) and 1990 <= y <= 2030:
                m = rd.get("month")
                d = rd.get("day")
                if isinstance(m, int) and 1 <= m <= 12 and isinstance(d, int) and 1 <= d <= 31:
                    dates.append(f"{y:04d}-{m:02d}-{d:02d}")
                elif isinstance(m, int) and 1 <= m <= 12:
                    dates.append(f"{y:04d}-{m:02d}")
                else:
                    dates.append(f"{y:04d}")
        if dates:
            dates.sort()
            return dates[0]
        return extract_date(item.get("publishDate")) or extract_date(item.get("releaseDate"))

    def lookup_song(
        self, artist_variants: list[str], title: str, duration_sec: float | None
    ) -> dict[str, Any] | None:
        params = {
            "query": title,
            "nameMatchMode": "Auto",
            "sort": "RatingScore",
            "maxResults": 8,
            "fields": "Tags,MainPicture,Artists,Albums",
        }
        url = f"{self.base_url}/songs?{urllib.parse.urlencode(params)}"
        data, _ = http_get_json(url, self.limiter)
        items = (data or {}).get("items") or []
        if not items:
            return None

        best: dict[str, Any] | None = None
        best_score = 0.0
        for item in items:
            names = [str(item.get("name") or ""), str(item.get("defaultName") or "")]
            if item.get("additionalNames"):
                names.extend(x.strip() for x in str(item["additionalNames"]).split(","))
            t_sim = max((text_similarity(title, n) for n in names if n), default=0.0)
            if t_sim < 0.50:
                continue
            if not self._matches_artist(item, artist_variants):
                continue
            score = t_sim
            dur = item.get("lengthSeconds")
            if duration_sec and duration_sec > 0 and isinstance(dur, (int, float)) and dur > 0:
                diff = abs(float(dur) - duration_sec)
                if diff <= 10.0:
                    score += 0.25
                elif diff <= 30.0:
                    score += 0.08
                elif diff > 60.0:
                    score -= 0.30
            if item.get("tags"):
                score += 0.05
            if score > best_score:
                best_score = score
                best = item

        if not best or best_score < 0.60:
            return None
        pic = best.get("mainPicture") or {}
        cover_url = pic.get("urlOriginal") or pic.get("urlThumb") or pic.get("urlSmallThumb")
        return {
            "song_id": best.get("id"),
            "tags": self._extract_tags(best),
            "date": self._extract_date(best),
            "cover_url": cover_url,
        }

    def lookup_artist(self, artist_variants: list[str]) -> dict[str, Any] | None:
        for variant in artist_variants[:2]:
            if len(variant) < 2:
                continue
            params = {
                "query": variant,
                "nameMatchMode": "Auto",
                "sort": "FollowerCount",
                "maxResults": 5,
                "fields": "Tags,MainPicture,AdditionalNames",
            }
            url = f"{self.base_url}/artists?{urllib.parse.urlencode(params)}"
            data, _ = http_get_json(url, self.limiter)
            for item in (data or {}).get("items") or []:
                names = [str(item.get("name") or ""), str(item.get("defaultName") or "")]
                if item.get("additionalNames"):
                    names.extend(x.strip() for x in str(item["additionalNames"]).split(","))
                if any(
                    norm_key(variant) == norm_key(n) or text_similarity(variant, n) >= 0.85
                    for n in names
                    if n
                ):
                    return {
                        "artist_id": item.get("id"),
                        "tags": self._extract_tags(item),
                    }
        return None


class MusicBrainzClient:
    def __init__(self) -> None:
        # MusicBrainz policy: at most 1 request per second per IP.
        self.limiter = RateLimiter(1.12)

    def lookup_recording(
        self, artist_variants: list[str], title: str, duration_sec: float | None
    ) -> dict[str, Any] | None:
        def esc(s: str) -> str:
            return s.replace('"', r'\"').strip()

        q_parts = [f'recording:"{esc(title)}"']
        if artist_variants:
            q_parts.append(f'artist:"{esc(artist_variants[0])}"')
        query = " AND ".join(q_parts)
        url = f"{MB_API}/recording/?{urllib.parse.urlencode({'query': query, 'fmt': 'json', 'limit': 6})}"
        data, _ = http_get_json(url, self.limiter)
        recordings = (data or {}).get("recordings") or []
        if not recordings and len(artist_variants) > 1:
            query2 = f'recording:"{esc(title)}" AND artist:"{esc(artist_variants[1])}"'
            url2 = f"{MB_API}/recording/?{urllib.parse.urlencode({'query': query2, 'fmt': 'json', 'limit': 6})}"
            data2, _ = http_get_json(url2, self.limiter)
            recordings = (data2 or {}).get("recordings") or []
        if not recordings:
            return None

        best: dict[str, Any] | None = None
        best_score = -1.0
        for rec in recordings:
            score = float(rec.get("score") or 0.0)
            if rec.get("video"):
                score -= 18.0
            length_ms = rec.get("length")
            if duration_sec and duration_sec > 0 and isinstance(length_ms, (int, float)) and length_ms > 0:
                diff = abs((length_ms / 1000.0) - duration_sec)
                if diff <= 5.0:
                    score += 16.0
                elif diff <= 15.0:
                    score += 6.0
                elif diff > 45.0:
                    score -= 35.0
            if score > best_score:
                best_score = score
                best = rec

        if not best or best_score < 60.0:
            return None

        releases = best.get("releases") or []
        dated_releases = [(r.get("date") or "", r) for r in releases if (r.get("date") or "").strip()]
        dated_releases.sort(key=lambda pair: pair[0])
        chosen_release = dated_releases[0][1] if dated_releases else (releases[0] if releases else None)
        earliest_date = best.get("first-release-date") or (dated_releases[0][0] if dated_releases else "")
        clean_date = extract_date(earliest_date)

        artist_credits = best.get("artist-credit") or []
        mbid_artist = None
        if artist_credits and isinstance(artist_credits[0], dict):
            mbid_artist = (artist_credits[0].get("artist") or {}).get("id") or None

        tags: list[tuple[str, int, str]] = []
        for item in best.get("tags") or []:
            name = (item.get("name") or "").strip()
            try:
                count = int(item.get("count") or 1)
            except (TypeError, ValueError):
                count = 1
            if name and count > 0:
                tags.append((name, count, "tag"))

        return {
            "mbid_recording": best.get("id"),
            "mbid_release": chosen_release.get("id") if chosen_release else None,
            "mbid_artist": mbid_artist,
            "date": clean_date,
            "tags": tags,
        }

    def lookup_artist(self, artist_variants: list[str], mbid_artist: str | None = None) -> dict[str, Any] | None:
        if not mbid_artist:
            for variant in artist_variants[:2]:
                esc = variant.replace('"', r'\"').strip()
                url = f"{MB_API}/artist/?{urllib.parse.urlencode({'query': f'artist:\"{esc}\"', 'fmt': 'json', 'limit': 3})}"
                data, _ = http_get_json(url, self.limiter)
                for item in (data or {}).get("artists") or []:
                    score = float(item.get("score") or 0)
                    name = item.get("name") or ""
                    if score >= 85 and text_similarity(variant, name) >= 0.72:
                        mbid_artist = item.get("id")
                        break
                if mbid_artist:
                    break
        if not mbid_artist:
            return None

        url = f"{MB_API}/artist/{mbid_artist}?inc=tags+genres+url-rels&fmt=json"
        data, _ = http_get_json(url, self.limiter)
        if not isinstance(data, dict) or not data.get("id"):
            return None

        tags: list[tuple[str, int, str]] = []
        seen: set[str] = set()
        for item in data.get("genres") or []:
            name = (item.get("name") or "").strip()
            try:
                count = max(1, int(item.get("count") or 1))
            except (TypeError, ValueError):
                count = 1
            if name:
                tags.append((name, count, "Genres"))
                seen.add(name.lower())
        for item in data.get("tags") or []:
            name = (item.get("name") or "").strip()
            try:
                count = int(item.get("count") or 1)
            except (TypeError, ValueError):
                count = 1
            if name and count > 0 and name.lower() not in seen:
                tags.append((name, count, "tag"))

        wikidata_qid = None
        for rel in data.get("relations") or []:
            if rel.get("type") == "wikidata":
                res = ((rel.get("url") or {}).get("resource") or "")
                qm = QID_RE.search(res)
                if qm:
                    wikidata_qid = qm.group(1)
                    break

        return {
            "mbid_artist": mbid_artist,
            "tags": tags,
            "wikidata_qid": wikidata_qid,
        }


class ListenBrainzClient:
    def __init__(self) -> None:
        self.limiter = RateLimiter(0.35)

    def recording_metadata(self, mbid_recording: str) -> dict[str, Any] | None:
        url = f"{LB_API}/metadata/recording/?recording_mbids={mbid_recording}&inc=artist+tag+release"
        data, _ = http_get_json(url, self.limiter)
        if not isinstance(data, dict) or not data:
            return None
        entry = data.get(mbid_recording) or next(iter(data.values()), None)
        if not isinstance(entry, dict):
            return None

        tags: list[tuple[str, int, str, str]] = []
        tag_block = entry.get("tag") or {}
        for bucket, src_label in (
            ("recording", "listenbrainz_recording"),
            ("release_group", "listenbrainz_rg"),
            ("artist", "listenbrainz_artist"),
        ):
            for item in tag_block.get(bucket) or []:
                name = (item.get("tag") or "").strip()
                try:
                    count = max(1, int(item.get("count") or 1))
                except (TypeError, ValueError):
                    count = 1
                if name:
                    tags.append((name, count, src_label, "Genres" if item.get("genre_mbid") else "tag"))

        release = entry.get("release") or {}
        rel_year = extract_date(str(release.get("year") or ""))
        rec_date = extract_date((entry.get("recording") or {}).get("first_release_date"))
        caa_mbid = release.get("caa_release_mbid") or None

        wikidata_qid = None
        for a in (entry.get("artist") or {}).get("artists") or []:
            rels = a.get("rels") or {}
            wd = rels.get("wikidata") or ""
            qm = QID_RE.search(wd)
            if qm:
                wikidata_qid = qm.group(1)
                break

        return {
            "tags": tags,
            "date": rec_date or rel_year,
            "caa_release_mbid": caa_mbid,
            "wikidata_qid": wikidata_qid,
        }

    def similar_artists(self, mbid_artist: str, limit: int = 15) -> list[tuple[str, float, str | None]]:
        url = f"{LB_LABS_API}/similar-artists/json"
        payload = [{"artist_mbids": [mbid_artist], "algorithm": LB_SIM_ARTISTS_ALGO}]
        data, _ = http_post_json(url, self.limiter, payload)
        if not isinstance(data, list) or not data:
            return []
        max_score = max(float(item.get("score") or 0.0) for item in data) or 1.0
        out: list[tuple[str, float, str | None]] = []
        for item in data[:limit]:
            name = (item.get("name") or "").strip()
            mbid = (item.get("artist_mbid") or "").strip() or None
            try:
                norm_score = round(float(item.get("score") or 0.0) / max_score, 4)
            except (TypeError, ValueError):
                norm_score = 0.0
            if name:
                out.append((name, norm_score, mbid))
        return out

    def similar_recordings(self, mbid_recording: str, limit: int = 10) -> list[tuple[str, str, float]]:
        url = f"{LB_LABS_API}/similar-recordings/json"
        payload = [{"recording_mbids": [mbid_recording], "algorithm": LB_SIM_RECORDINGS_ALGO}]
        data, _ = http_post_json(url, self.limiter, payload)
        if not isinstance(data, list) or not data:
            return []
        max_score = max(float(item.get("score") or 0.0) for item in data) or 1.0
        out: list[tuple[str, str, float]] = []
        for item in data[:limit]:
            sim_artist = (item.get("artist_credit_name") or item.get("artist_name") or "").strip()
            sim_title = (item.get("recording_name") or item.get("name") or "").strip()
            try:
                norm_score = round(float(item.get("score") or 0.0) / max_score, 4)
            except (TypeError, ValueError):
                norm_score = 0.0
            if sim_artist and sim_title:
                out.append((sim_artist, sim_title, norm_score))
        return out


class ItunesClient:
    def __init__(self) -> None:
        # iTunes Search API: ~20 req/min safely.
        self.limiter = RateLimiter(3.1)

    def lookup(
        self, artist_variants: list[str], title: str, duration_sec: float | None
    ) -> dict[str, Any] | None:
        term = f"{artist_variants[0]} {title}".strip() if artist_variants else title.strip()
        url = f"{ITUNES_API}?{urllib.parse.urlencode({'term': term, 'entity': 'song', 'limit': 5})}"
        data, _ = http_get_json(url, self.limiter)
        results = (data or {}).get("results") or []
        if not results:
            return None

        best: dict[str, Any] | None = None
        best_score = 0.0
        for item in results:
            it_title = item.get("trackName") or ""
            it_artist = item.get("artistName") or ""
            t_sim = text_similarity(title, it_title)
            a_sim = max((text_similarity(v, it_artist) for v in artist_variants), default=0.5) if artist_variants else 0.5
            score = t_sim * 0.55 + a_sim * 0.45
            dur_ms = item.get("trackTimeMillis")
            if duration_sec and duration_sec > 0 and isinstance(dur_ms, (int, float)) and dur_ms > 0:
                diff = abs((float(dur_ms) / 1000.0) - duration_sec)
                if diff <= 8.0:
                    score += 0.14
                elif diff > 45.0:
                    score -= 0.30
            if score > best_score and t_sim >= 0.45 and (not artist_variants or a_sim >= 0.35):
                best_score = score
                best = item

        if not best or best_score < 0.62:
            return None
        art = (best.get("artworkUrl100") or "").replace("100x100bb", "600x600bb") or None
        genre = (best.get("primaryGenreName") or "").strip() or None
        return {
            "genre": genre,
            "date": extract_date(best.get("releaseDate")),
            "cover_url": art,
        }


class WikidataClient:
    def __init__(self) -> None:
        self.limiter = RateLimiter(0.5)

    def _sparql_genres(self, query: str) -> list[str]:
        url = f"{WIKIDATA_SPARQL}?{urllib.parse.urlencode({'format': 'json', 'query': query})}"
        data, _ = http_get_json(url, self.limiter, timeout=15.0)
        bindings = ((data or {}).get("results") or {}).get("bindings") or []
        genres: list[str] = []
        seen: set[str] = set()
        for row in bindings:
            val = ((row.get("genreLabel") or {}).get("value") or "").strip()
            if val and not re.fullmatch(r"Q\d+", val) and val.lower() not in seen:
                genres.append(val)
                seen.add(val.lower())
        return genres

    def lookup_artist_genres(
        self,
        artist_variants: list[str],
        *,
        wikidata_qid: str | None = None,
        mbid_artist: str | None = None,
    ) -> list[str]:
        if wikidata_qid and QID_RE.fullmatch(wikidata_qid):
            q = (
                f"SELECT ?genreLabel WHERE {{ wd:{wikidata_qid} wdt:P136 ?genre. "
                f'SERVICE wikibase:label {{ bd:serviceParam wikibase:language "en,ru". }} }} LIMIT 12'
            )
            genres = self._sparql_genres(q)
            if genres:
                return genres

        if mbid_artist:
            q = (
                f'SELECT ?genreLabel WHERE {{ ?item wdt:P434 "{mbid_artist}". '
                f'?item wdt:P136 ?genre. SERVICE wikibase:label {{ bd:serviceParam wikibase:language "en,ru". }} }} LIMIT 12'
            )
            genres = self._sparql_genres(q)
            if genres:
                return genres

        for variant in artist_variants[:2]:
            lang = "ru" if CYRILLIC_RE.search(variant) else "en"
            params = {
                "action": "wbsearchentities",
                "search": variant,
                "language": lang,
                "format": "json",
                "limit": 5,
            }
            url = f"{WIKIDATA_API}?{urllib.parse.urlencode(params)}"
            data, _ = http_get_json(url, self.limiter, timeout=15.0)
            for item in (data or {}).get("search") or []:
                desc = (item.get("description") or "").lower()
                label = item.get("label") or ""
                if not any(hint in desc for hint in WIKIDATA_MUSIC_HINTS):
                    continue
                if text_similarity(variant, label) < 0.65:
                    continue
                qid = item.get("id") or ""
                if QID_RE.fullmatch(qid):
                    q = (
                        f"SELECT ?genreLabel WHERE {{ wd:{qid} wdt:P136 ?genre. "
                        f'SERVICE wikibase:label {{ bd:serviceParam wikibase:language "en,ru". }} }} LIMIT 12'
                    )
                    genres = self._sparql_genres(q)
                    if genres:
                        return genres
        return []


class DiscogsClient:
    """Optional client (active only when DISCOGS_TOKEN / --discogs-token is provided)."""

    def __init__(self, token: str) -> None:
        self.token = token.strip()
        self.limiter = RateLimiter(1.05)
        self.auth_failed = False
        self._warn_lock = threading.Lock()

    def lookup(self, artist_variants: list[str], title: str) -> dict[str, Any] | None:
        if self.auth_failed:
            return None
        q = f"{artist_variants[0]} {title}".strip() if artist_variants else title.strip()
        url = f"{DISCOGS_API}/database/search?{urllib.parse.urlencode({'q': q, 'type': 'release', 'per_page': 5})}"
        data, status = http_get_json(
            url,
            self.limiter,
            extra_headers={"Authorization": f"Discogs token={self.token}"},
        )
        if status == 401:
            with self._warn_lock:
                if not self.auth_failed:
                    self.auth_failed = True
                    print(
                        "[WARN] Discogs отклонил токен (HTTP 401) — отключаю Discogs на этот запуск. "
                        "Проверьте файл local-data/secrets/.discogs-token или DISCOGS_TOKEN.",
                        file=sys.stderr,
                        flush=True,
                    )
            return None
        results = (data or {}).get("results") or []
        if not results:
            return None
        best = None
        best_score = 0.0
        for item in results:
            it_title = item.get("title") or ""
            t_sim = text_similarity(title, it_title)
            a_sim = max((text_similarity(v, it_title) for v in artist_variants), default=0.5) if artist_variants else 0.5
            score = t_sim * 0.55 + a_sim * 0.45
            if score > best_score and t_sim >= 0.40:
                best_score = score
                best = item
        if not best or best_score < 0.50:
            return None
        cover = best.get("cover_image") or ""
        if "spacer.gif" in cover:
            cover = ""
        return {
            "genres": [str(g).strip() for g in (best.get("genre") or []) if str(g).strip()],
            "styles": [str(s).strip() for s in (best.get("style") or []) if str(s).strip()],
            "date": extract_date(str(best.get("year") or "")),
            "cover_url": cover or None,
        }


# ---------------------------------------------------------------------------
# Local tag reading (mutagen -> scan cache -> ffprobe -> filename) & writing
# ---------------------------------------------------------------------------

def import_mutagen():
    try:
        import mutagen  # type: ignore
        from mutagen.flac import FLAC, Picture  # type: ignore
        from mutagen.id3 import APIC, ID3, ID3NoHeaderError, TCON, TDRC  # type: ignore
        from mutagen.mp4 import MP4, MP4Cover  # type: ignore
        from mutagen.oggopus import OggOpus  # type: ignore
        return {
            "mutagen": mutagen,
            "FLAC": FLAC,
            "Picture": Picture,
            "APIC": APIC,
            "ID3": ID3,
            "ID3NoHeaderError": ID3NoHeaderError,
            "TCON": TCON,
            "TDRC": TDRC,
            "MP4": MP4,
            "MP4Cover": MP4Cover,
            "OggOpus": OggOpus,
        }
    except ImportError:
        return None


def load_scan_cache(cache_path: Path | None) -> dict[str, dict[str, Any]]:
    if not cache_path or not cache_path.is_file():
        return {}
    try:
        raw = json.loads(cache_path.read_text(encoding="utf-8"))
        if isinstance(raw, list):
            return {str(r["path"]).lower(): r for r in raw if isinstance(r, dict) and r.get("path")}
    except (OSError, json.JSONDecodeError):
        pass
    return {}


def read_tags_ffprobe(path: Path) -> dict[str, Any]:
    info: dict[str, Any] = {
        "artist": "", "title": "", "album": "", "date": "", "genre": "",
        "has_cover": False, "duration": None,
    }
    if not shutil.which("ffprobe"):
        return info
    try:
        proc = subprocess.run(
            ["ffprobe", "-v", "quiet", "-print_format", "json", "-show_format", "-show_streams", str(path)],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=15,
        )
        if proc.returncode != 0 or not proc.stdout:
            return info
        data = json.loads(proc.stdout)
        fmt = data.get("format") or {}
        dur = fmt.get("duration")
        if dur is not None:
            info["duration"] = float(dur)
        tags: dict[str, str] = {}
        for k, v in (fmt.get("tags") or {}).items():
            tags[k.lower()] = str(v)
        for st in data.get("streams") or []:
            if st.get("codec_type") == "video":
                info["has_cover"] = True
            for k, v in (st.get("tags") or {}).items():
                tags.setdefault(k.lower(), str(v))
        info["artist"] = tags.get("artist") or tags.get("album_artist") or ""
        info["title"] = tags.get("title") or ""
        info["album"] = tags.get("album") or ""
        info["date"] = tags.get("date") or tags.get("year") or ""
        info["genre"] = tags.get("genre") or ""
        if tags.get("metadata_block_picture"):
            info["has_cover"] = True
    except (OSError, subprocess.SubprocessError, ValueError, json.JSONDecodeError):
        pass
    return info


def read_local_tags(
    path: Path,
    m: dict[str, Any] | None,
    scan_cache: dict[str, dict[str, Any]],
) -> dict[str, Any]:
    info: dict[str, Any] = {
        "artist": "", "title": "", "album": "", "date": "", "genre": "",
        "has_cover": False, "duration": None,
    }
    ext = path.suffix.lower()
    if m is not None:
        audio = m["mutagen"].File(str(path))
        if audio is not None and getattr(audio, "info", None) is not None:
            length = getattr(audio.info, "length", None)
            if isinstance(length, (int, float)) and length > 0:
                info["duration"] = float(length)
        if ext in (".opus", ".ogg", ".oga", ".flac") and audio is not None and audio.tags is not None:
            tags = audio.tags
            info["artist"] = (tags.get("artist") or [""])[0]
            info["title"] = (tags.get("title") or [""])[0]
            info["album"] = (tags.get("album") or [""])[0]
            info["date"] = (tags.get("date") or tags.get("year") or [""])[0]
            info["genre"] = (tags.get("genre") or [""])[0]
            if ext == ".flac":
                info["has_cover"] = bool(getattr(audio, "pictures", []))
            else:
                info["has_cover"] = bool(tags.get("metadata_block_picture"))
        elif ext == ".mp3":
            try:
                id3 = m["ID3"](str(path))
                info["artist"] = str(id3.get("TPE1", "")) or ""
                info["title"] = str(id3.get("TIT2", "")) or ""
                info["album"] = str(id3.get("TALB", "")) or ""
                info["date"] = str(id3.get("TDRC", "")) or ""
                info["genre"] = str(id3.get("TCON", "")) or ""
                info["has_cover"] = any(k.startswith("APIC") for k in id3.keys())
            except m["ID3NoHeaderError"]:
                pass
        elif ext == ".m4a" and audio is not None and audio.tags is not None:
            tags = audio.tags
            info["artist"] = (tags.get("\xa9ART") or [""])[0]
            info["title"] = (tags.get("\xa9nam") or [""])[0]
            info["album"] = (tags.get("\xa9alb") or [""])[0]
            info["date"] = (tags.get("\xa9day") or [""])[0]
            info["genre"] = (tags.get("\xa9gen") or [""])[0]
            info["has_cover"] = bool(tags.get("covr"))
    else:
        cached = scan_cache.get(str(path).lower())
        if cached:
            info["artist"] = str(cached.get("artist") or "")
            info["title"] = str(cached.get("title") or "")
            info["album"] = str(cached.get("album") or "")
            info["date"] = str(cached.get("date") or cached.get("year") or "")
            info["genre"] = str(cached.get("genre") or "")
            info["has_cover"] = bool(cached.get("has_cover"))
            dur = cached.get("duration")
            if isinstance(dur, (int, float)) and dur > 0:
                info["duration"] = float(dur)
        else:
            info = read_tags_ffprobe(path)

    if not info["artist"] or not info["title"]:
        fa, ft = guess_artist_title(path)
        info["artist"] = info["artist"] or fa
        info["title"] = info["title"] or ft
    return info


def normalize_cover_image(
    raw_bytes: bytes,
    max_dim: int = 600,
    quality: int = 86,
) -> tuple[bytes, str, int, int] | None:
    """Resize/convert cover bytes to baseline RGB JPEG <= max_dim via Pillow."""
    if not raw_bytes or len(raw_bytes) < 512:
        return None
    try:
        from PIL import Image  # type: ignore

        with Image.open(io.BytesIO(raw_bytes)) as img:
            if img.mode in ("RGBA", "LA", "P"):
                bg = Image.new("RGB", img.size, (0, 0, 0))
                rgba = img.convert("RGBA")
                bg.paste(rgba, mask=rgba.split()[-1])
                rgb = bg
            elif img.mode != "RGB":
                rgb = img.convert("RGB")
            else:
                rgb = img
            if max_dim > 0 and (rgb.width > max_dim or rgb.height > max_dim):
                rgb.thumbnail((max_dim, max_dim), Image.Resampling.LANCZOS)
            out = io.BytesIO()
            rgb.save(out, format="JPEG", quality=quality, optimize=True)
            return out.getvalue(), "image/jpeg", rgb.width, rgb.height
    except Exception:
        if raw_bytes.startswith(b"\xff\xd8\xff"):
            return raw_bytes, "image/jpeg", 0, 0
        if raw_bytes.startswith(b"\x89PNG"):
            return raw_bytes, "image/png", 0, 0
        return None


def write_base_tags(
    path: Path,
    m: dict[str, Any],
    *,
    date: str | None,
    genre: str | None,
    cover_bytes: bytes | None,
    cover_mime: str | None,
    cover_width: int = 0,
    cover_height: int = 0,
    overwrite: bool,
    stats_out: dict[str, int] | None = None,
) -> bool:
    """Write date, genre, and optional cover art into the audio file. Returns True if modified."""
    ext = path.suffix.lower()
    changed = False

    def mark(field: str) -> None:
        nonlocal changed
        changed = True
        if stats_out is not None:
            stats_out[field] = stats_out.get(field, 0) + 1

    if ext == ".opus":
        audio = m["OggOpus"](str(path))
        if date and (overwrite or not audio.get("date")):
            audio["date"] = [date]
            mark("date")
        if genre and (overwrite or not audio.get("genre")):
            audio["genre"] = [genre]
            mark("genre")
        if cover_bytes and (overwrite or not audio.get("metadata_block_picture")):
            pic = m["Picture"]()
            pic.type = 3
            pic.mime = cover_mime or "image/jpeg"
            if cover_width > 0 and cover_height > 0:
                pic.width = cover_width
                pic.height = cover_height
                pic.depth = 24
            pic.data = cover_bytes
            audio["metadata_block_picture"] = [base64.b64encode(pic.write()).decode("ascii")]
            mark("cover")
        if changed:
            audio.save()
        return changed

    if ext == ".flac":
        audio = m["FLAC"](str(path))
        if date and (overwrite or not audio.get("date")):
            audio["date"] = [date]
            mark("date")
        if genre and (overwrite or not audio.get("genre")):
            audio["genre"] = [genre]
            mark("genre")
        if cover_bytes and (overwrite or not audio.pictures):
            pic = m["Picture"]()
            pic.type = 3
            pic.mime = cover_mime or "image/jpeg"
            if cover_width > 0 and cover_height > 0:
                pic.width = cover_width
                pic.height = cover_height
                pic.depth = 24
            pic.data = cover_bytes
            if overwrite:
                audio.clear_pictures()
            audio.add_picture(pic)
            mark("cover")
        if changed:
            audio.save()
        return changed

    if ext == ".mp3":
        try:
            id3 = m["ID3"](str(path))
        except m["ID3NoHeaderError"]:
            id3 = m["ID3"]()
        if date and (overwrite or "TDRC" not in id3):
            id3.add(m["TDRC"](encoding=3, text=date))
            mark("date")
        if genre and (overwrite or "TCON" not in id3):
            id3.add(m["TCON"](encoding=3, text=genre))
            mark("genre")
        if cover_bytes and (overwrite or not any(k.startswith("APIC") for k in id3.keys())):
            if overwrite:
                id3.delall("APIC")
            id3.add(m["APIC"](encoding=3, mime=cover_mime or "image/jpeg", type=3, desc="Cover", data=cover_bytes))
            mark("cover")
        if changed:
            id3.save(str(path))
        return changed

    if ext == ".m4a":
        audio = m["MP4"](str(path))
        if date and (overwrite or not audio.get("\xa9day")):
            audio["\xa9day"] = [date]
            mark("date")
        if genre and (overwrite or not audio.get("\xa9gen")):
            audio["\xa9gen"] = [genre]
            mark("genre")
        if cover_bytes and (overwrite or not audio.get("covr")):
            fmt = m["MP4Cover"].FORMAT_PNG if cover_mime == "image/png" else m["MP4Cover"].FORMAT_JPEG
            audio["covr"] = [m["MP4Cover"](cover_bytes, imageformat=fmt)]
            mark("cover")
        if changed:
            audio.save()
        return changed

    return False


def recompute_genres_in_db(conn: sqlite3.Connection) -> None:
    """Recompute tracks.genre from existing track_tags offline with GENRE_ALIASES & noise cleanup."""
    before_rows = conn.execute("SELECT path, genre FROM tracks").fetchall()
    before_counts: Counter[str] = Counter((r["genre"] or "") for r in before_rows if (r["genre"] or "").strip())

    tags_by_path: dict[str, list[tuple[str, int, str, str]]] = {}
    for row in conn.execute("SELECT track_path, tag, weight, source, category FROM track_tags"):
        tags_by_path.setdefault(row["track_path"], []).append(
            (row["tag"], int(row["weight"]), row["source"], row["category"])
        )

    changed = 0
    updates: list[tuple[str | None, str]] = []
    for r in before_rows:
        p = r["path"]
        old_g = (r["genre"] or "").strip() or None
        t_list = tags_by_path.get(p) or []
        new_g = pick_primary_genre(t_list) if t_list else None
        if new_g != old_g:
            changed += 1
            updates.append((new_g, p))

    if updates:
        conn.executemany("UPDATE tracks SET genre = ? WHERE path = ?", updates)
        conn.commit()

    after_rows = conn.execute("SELECT genre FROM tracks WHERE genre IS NOT NULL AND genre != ''").fetchall()
    after_counts: Counter[str] = Counter(r["genre"] for r in after_rows)
    cjk_after = sum(c for g, c in after_counts.items() if CJK_RE.search(g))

    print(f"Пересчитано жанров в базе: {len(before_rows)} треков | изменено: {changed}")
    print(f"  Всего с жанром: {len(after_rows)} / {len(before_rows)} (было {sum(before_counts.values())})")
    print(f"  Aziatische Muziek: {before_counts.get('Aziatische Muziek', 0)} → {after_counts.get('Aziatische Muziek', 0)}")
    print(f"  Klassiek:          {before_counts.get('Klassiek', 0)} → {after_counts.get('Klassiek', 0)}")
    print(f"  Films/Games:       {before_counts.get('Films/Games', 0)} → {after_counts.get('Films/Games', 0)}")
    print(f"  Covers (как жанр): {before_counts.get('Covers', 0)} → {after_counts.get('Covers', 0)}")
    print(f"  CJK в genre:       {sum(c for g, c in before_counts.items() if CJK_RE.search(g))} → {cjk_after}")
    print("\n--- Топ-25 жанров после очистки ---")
    for g, c in after_counts.most_common(25):
        print(f"  {g:30s} {c}")


def embed_from_db(
    conn: sqlite3.Connection,
    m: dict[str, Any],
    *,
    cover_cache_dir: Path,
    cover_max_dim: int,
    skip_covers: bool,
    overwrite: bool,
    limit: int,
    workers: int,
    emit,
) -> None:
    """Download unique covers (cached) and embed date/genre/cover from SQLite into audio files."""
    rows = conn.execute(
        """
        SELECT path, date, genre, mbid_release, cover_url, cover_source, cover_embedded, tags_written
        FROM tracks
        WHERE (? OR tags_written = 0)
          AND (
            (date IS NOT NULL AND date != '')
            OR (genre IS NOT NULL AND genre != '')
            OR (cover_url IS NOT NULL AND cover_url != '')
          )
        ORDER BY path
        """,
        (1 if overwrite else 0,),
    ).fetchall()
    if limit > 0:
        rows = rows[:limit]
    total = len(rows)
    if total == 0:
        emit("Нет треков для вшивания тегов/обложек.")
        return

    cover_cache_dir.mkdir(parents=True, exist_ok=True)
    # Build unique cover URLs to download once.
    url_to_info: dict[str, tuple[Path, str]] = {}
    if not skip_covers:
        for r in rows:
            u = (r["cover_url"] or "").strip()
            if not u or (not overwrite and r["cover_embedded"]):
                continue
            if u not in url_to_info:
                digest = hashlib.sha1(u.encode("utf-8")).hexdigest()
                url_to_info[u] = (cover_cache_dir / f"{digest}.jpg", (r["cover_source"] or "").strip())

    dl_workers = max(1, min(workers, 12))
    dl_ok = 0
    dl_cached = 0
    dl_fail = 0
    dl_lock = threading.Lock()
    cdn_limiter = RateLimiter(0.05)
    caa_limiter = RateLimiter(0.9)

    def fetch_cover_to_cache(url: str, cache_path: Path, src_hint: str) -> None:
        nonlocal dl_ok, dl_cached, dl_fail
        if cache_path.is_file() and cache_path.stat().st_size > 512:
            with dl_lock:
                dl_cached += 1
            return
        lim = caa_limiter if (src_hint == "caa" or "coverartarchive.org" in url) else cdn_limiter
        raw, _ = download_image(url, lim)
        norm = normalize_cover_image(raw, max_dim=cover_max_dim) if raw else None
        if norm:
            jpeg_bytes, _, _, _ = norm
            tmp = cache_path.with_suffix(".tmp")
            tmp.write_bytes(jpeg_bytes)
            tmp.replace(cache_path)
            with dl_lock:
                dl_ok += 1
        else:
            with dl_lock:
                dl_fail += 1

    if url_to_info:
        emit(
            f"Подготовка обложек: {len(url_to_info)} уникальных URL "
            f"(макс. {cover_max_dim}×{cover_max_dim} JPEG, потоков: {dl_workers})..."
        )
        t_dl = time.monotonic()
        done_dl = 0
        with ThreadPoolExecutor(max_workers=dl_workers) as pool:
            futs = [pool.submit(fetch_cover_to_cache, u, cp, sh) for u, (cp, sh) in url_to_info.items()]
            for fut in as_completed(futs):
                fut.result()
                done_dl += 1
                if done_dl % 250 == 0 or done_dl == len(url_to_info):
                    elapsed = max(time.monotonic() - t_dl, 0.001)
                    rate = done_dl / elapsed
                    eta_s = (len(url_to_info) - done_dl) / rate if rate > 0 else 0.0
                    emit(
                        f"  [обложки {done_dl}/{len(url_to_info)} | {rate:.1f} шт/с | ETA {eta_s / 60.0:.1f}м] "
                        f"скачано={dl_ok}, кеш={dl_cached}, сбоев={dl_fail}"
                    )

    emit(f"Вшивание тегов и обложек в {total} файлов (overwrite={overwrite})...")
    t_wr = time.monotonic()
    updated_files = 0
    dates_written = 0
    genres_written = 0
    covers_written = 0
    missing_files = 0
    write_errors = 0
    fallback_dl_ok = 0
    step = 1 if total <= 25 else 50

    for idx, r in enumerate(rows, 1):
        p_str = r["path"]
        p = Path(p_str)
        if not p.is_file():
            missing_files += 1
            continue
        date = extract_date(r["date"])
        genre = (r["genre"] or "").strip() or None
        cover_bytes: bytes | None = None
        cover_mime: str | None = None
        cw = ch = 0
        cover_done = bool(r["cover_embedded"])
        cover_url = (r["cover_url"] or "").strip() or None
        cover_source = (r["cover_source"] or "").strip() or None

        if not skip_covers and (overwrite or not cover_done):
            if cover_url and cover_url in url_to_info:
                cp = url_to_info[cover_url][0]
                if cp.is_file() and cp.stat().st_size > 512:
                    cover_bytes = cp.read_bytes()
                    cover_mime = "image/jpeg"
                    try:
                        from PIL import Image  # type: ignore

                        with Image.open(io.BytesIO(cover_bytes)) as im:
                            cw, ch = im.size
                    except Exception:
                        pass
            # Fallback to Cover Art Archive if primary URL failed to download.
            if not cover_bytes and cover_source != "caa" and r["mbid_release"]:
                alt_url = f"{CAA_URL}/{r['mbid_release']}/front-500"
                raw_alt, _ = download_image(alt_url, caa_limiter)
                norm_alt = normalize_cover_image(raw_alt, max_dim=cover_max_dim) if raw_alt else None
                if norm_alt:
                    cover_bytes, cover_mime, cw, ch = norm_alt
                    cover_url = alt_url
                    cover_source = "caa"
                    fallback_dl_ok += 1

        f_stats: dict[str, int] = {}
        try:
            did_write = write_base_tags(
                p,
                m,
                date=date,
                genre=genre,
                cover_bytes=cover_bytes,
                cover_mime=cover_mime,
                cover_width=cw,
                cover_height=ch,
                overwrite=overwrite,
                stats_out=f_stats,
            )
            if did_write:
                updated_files += 1
            dates_written += f_stats.get("date", 0)
            genres_written += f_stats.get("genre", 0)
            if f_stats.get("cover", 0):
                covers_written += 1
                cover_done = True
            conn.execute(
                """
                UPDATE tracks SET
                  cover_url = ?, cover_source = ?, cover_mime = COALESCE(?, cover_mime),
                  cover_embedded = ?, tags_written = 1, updated_at = ?, error = NULL
                WHERE path = ?
                """,
                (
                    cover_url,
                    cover_source,
                    cover_mime if f_stats.get("cover", 0) else None,
                    int(cover_done),
                    now_iso(),
                    p_str,
                ),
            )
        except Exception as exc:
            write_errors += 1
            conn.execute(
                "UPDATE tracks SET error = ?, updated_at = ? WHERE path = ?",
                (f"embed: {exc}", now_iso(), p_str),
            )
            emit(f"[ERR] {p.name}: {exc}", err=True)

        if idx % 50 == 0 or idx == total:
            conn.commit()
        if idx % step == 0 or idx == total:
            elapsed = max(time.monotonic() - t_wr, 0.001)
            rate = idx / elapsed
            eta_s = (total - idx) / rate if rate > 0 else 0.0
            emit(
                f"  [вшивание {idx}/{total} {100.0 * idx / total:.1f}% | {rate:.1f} ф/с | ETA {eta_s / 60.0:.1f}м] "
                f"обновлено={updated_files}, дат={dates_written}, жанров={genres_written}, обложек={covers_written}, ошибок={write_errors}"
            )

    conn.commit()
    emit(
        f"\nГотово! Обработано: {total} | изменено файлов: {updated_files} | "
        f"вшито дат: {dates_written} | жанров: {genres_written} | обложек: {covers_written} "
        f"(CAA fallback: {fallback_dl_ok}) | пропущено (нет файла): {missing_files} | ошибок записи: {write_errors} | сбоев обложек: {dl_fail}"
    )


# ---------------------------------------------------------------------------
# Diverse sampling & reporting
# ---------------------------------------------------------------------------

def select_diverse_files(
    files: list[Path],
    scan_cache: dict[str, dict[str, Any]],
    limit: int,
) -> list[Path]:
    """Pick up to `limit` tracks from distinct artists, prioritizing the real niche profile."""
    if limit <= 0:
        return files
    chosen: list[Path] = []
    used_paths: set[str] = set()
    used_artists: set[str] = set()

    def get_artist_label(p: Path) -> str:
        sc = scan_cache.get(str(p).lower())
        if sc and sc.get("artist"):
            return str(sc["artist"])
        return guess_artist_title(p)[0]

    artist_index: list[tuple[Path, str, str]] = []
    for p in files:
        a = get_artist_label(p)
        artist_index.append((p, a, a.lower()))

    for target in DIVERSE_SAMPLE_ARTISTS:
        if len(chosen) >= limit:
            break
        t_low = target.lower()
        for p, a, a_low in artist_index:
            p_key = str(p).lower()
            if p_key in used_paths:
                continue
            if t_low in a_low:
                chosen.append(p)
                used_paths.add(p_key)
                used_artists.add(a_low)
                break

    # Top up with any remaining distinct artists.
    for p, a, a_low in artist_index:
        if len(chosen) >= limit:
            break
        p_key = str(p).lower()
        if p_key in used_paths or (a_low and a_low in used_artists):
            continue
        chosen.append(p)
        used_paths.add(p_key)
        if a_low:
            used_artists.add(a_low)
    return chosen


def print_stats(conn: sqlite3.Connection) -> None:
    total = conn.execute("SELECT COUNT(*) FROM tracks").fetchone()[0]
    if total == 0:
        print("База пуста — треков ещё нет.")
        return
    with_genre = conn.execute("SELECT COUNT(*) FROM tracks WHERE genre IS NOT NULL AND genre != ''").fetchone()[0]
    with_date = conn.execute("SELECT COUNT(*) FROM tracks WHERE date IS NOT NULL AND date != ''").fetchone()[0]
    with_cover = conn.execute("SELECT COUNT(*) FROM tracks WHERE cover_url IS NOT NULL AND cover_url != ''").fetchone()[0]
    with_tags = conn.execute("SELECT COUNT(DISTINCT track_path) FROM track_tags").fetchone()[0]
    sim_artists = conn.execute("SELECT COUNT(*) FROM similar_artists").fetchone()[0]
    uniq_sim_src = conn.execute("SELECT COUNT(DISTINCT artist) FROM similar_artists").fetchone()[0]
    print(f"\n=== Статистика базы (треков: {total}) ===")
    print(f"  Жанр выбран:        {with_genre:4d} / {total} ({100.0 * with_genre / total:.1f}%)")
    print(f"  Любые теги:         {with_tags:4d} / {total} ({100.0 * with_tags / total:.1f}%)")
    print(f"  Год / дата:         {with_date:4d} / {total} ({100.0 * with_date / total:.1f}%)")
    print(f"  URL обложки:        {with_cover:4d} / {total} ({100.0 * with_cover / total:.1f}%)")
    print(f"  Похожих артистов:   {sim_artists} связей для {uniq_sim_src} исполнителей")

    print("\n--- Покрытие тегами по источникам ---")
    for row in conn.execute(
        "SELECT source, COUNT(DISTINCT track_path) AS trk, COUNT(*) AS cnt "
        "FROM track_tags GROUP BY source ORDER BY trk DESC, cnt DESC"
    ):
        print(f"  {row['source']:24s} треков: {row['trk']:4d} | тегов: {row['cnt']}")

    print("\n--- Топ-20 тегов ---")
    for row in conn.execute(
        "SELECT LOWER(tag) AS t, COUNT(DISTINCT track_path) AS c "
        "FROM track_tags GROUP BY LOWER(tag) ORDER BY c DESC LIMIT 20"
    ):
        print(f"  {row['t']:26s} {row['c']}")

    print("\n--- Примеры похожих артистов ---")
    for row in conn.execute(
        "SELECT artist, source, GROUP_CONCAT(similar_artist, ', ') AS sims FROM ("
        "  SELECT artist, source, similar_artist FROM similar_artists ORDER BY match_score DESC"
        ") GROUP BY artist, source LIMIT 12"
    ):
        sims = (row["sims"] or "")[:110]
        print(f"  {row['artist']} [{row['source']}]: {sims}")


# ---------------------------------------------------------------------------
# CLI & main enrichment cascade
# ---------------------------------------------------------------------------

def parse_args() -> argparse.Namespace:
    p = argparse.ArgumentParser(
        description="Обогащение метаданных локальной коллекции через бесплатный каскад из 9–10 источников (без Last.fm)."
    )
    p.add_argument("--music-dir", type=Path, default=Path(r"F:\musiclist"), help="Папка с музыкой (по умолчанию F:\\musiclist)")
    p.add_argument("--db", type=Path, default=None, help="Путь к SQLite-базе (по умолчанию <music-dir>\\metadata.db)")
    p.add_argument(
        "--scan-cache",
        type=Path,
        default=Path("local-data/reports/local-scan-cache.json"),
        help="Кеш локального скана (резервный источник тегов, если нет mutagen)",
    )
    p.add_argument("--discogs-token", default=os.environ.get("DISCOGS_TOKEN", ""), help="Опциональный бесплатный токен Discogs (или DISCOGS_TOKEN)")
    p.add_argument("--sources", default="all", help="Список источников через запятую или 'all'")
    p.add_argument("--force-all-sources", action="store_true", help="Опрашивать iTunes и Wikidata даже если данные уже найдены")
    p.add_argument("--skip-covers", action="store_true", help="Не скачивать байты обложек для вшивания (URL всё равно сохраняется)")
    p.add_argument("--dry-run", action="store_true", help="Сохранить данные в SQLite, но не менять аудиофайлы")
    p.add_argument("--no-write-tags", action="store_true", help="Только заполнить SQLite-базу, не писать теги в файлы")
    p.add_argument("--overwrite", action="store_true", help="Перезаписывать уже существующие date/genre/обложки")
    p.add_argument("--limit", type=int, default=0, help="Обработать не более N треков за запуск (0 = все)")
    p.add_argument("--workers", type=int, default=6, help="Количество параллельных потоков (1..12, по умолчанию 6)")
    p.add_argument("--log-file", type=Path, default=None, help="Дополнительно писать лог прогресса в файл (UTF-8)")
    p.add_argument("--sample-diverse", action="store_true", help="Выбрать разные нишевые артисты для показательного теста")
    p.add_argument("--init-db-only", action="store_true", help="Только создать схему SQLite и выйти")
    p.add_argument("--stats", action="store_true", help="Показать статистику уже заполненной SQLite-базы и выйти")
    p.add_argument("--recompute-genres", action="store_true", help="Офлайн пересчитать tracks.genre из track_tags с очисткой")
    p.add_argument("--embed-from-db", action="store_true", help="Вшить date, genre и обложки из готовой SQLite-базы в аудиофайлы")
    p.add_argument("--cover-max-dim", type=int, default=600, help="Максимальный размер стороны JPEG-обложки при вшивании (по умолчанию 600)")
    p.add_argument("--cover-cache", type=Path, default=Path("local-data/archive/cover-cache"), help="Папка кеша скачанных обложек")
    return p.parse_args()


def main() -> None:
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    if hasattr(sys.stderr, "reconfigure"):
        sys.stderr.reconfigure(encoding="utf-8", errors="replace")

    args = parse_args()
    db_path = args.db or (args.music_dir / "metadata.db")
    conn = open_db(db_path)

    if args.init_db_only:
        tables = [r[0] for r in conn.execute("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name").fetchall()]
        print(f"SQLite DB initialized: {db_path}")
        print(f"Tables: {', '.join(tables)}")
        conn.close()
        return

    if args.stats:
        print_stats(conn)
        conn.close()
        return

    if args.recompute_genres:
        recompute_genres_in_db(conn)
        conn.close()
        return

    if args.embed_from_db:
        m_emb = import_mutagen()
        if m_emb is None:
            print("Ошибка: для --embed-from-db нужна библиотека mutagen (pip install mutagen).", file=sys.stderr)
            conn.close()
            raise SystemExit(1)
        log_lock_e = threading.Lock()
        log_fh_e = None
        if args.log_file:
            args.log_file.parent.mkdir(parents=True, exist_ok=True)
            log_fh_e = args.log_file.open("a", encoding="utf-8", buffering=1)

        def emit_e(msg: str, *, err: bool = False) -> None:
            with log_lock_e:
                print(msg, file=sys.stderr if err else sys.stdout, flush=True)
                if log_fh_e is not None:
                    log_fh_e.write(msg + "\n")
                    log_fh_e.flush()

        embed_from_db(
            conn,
            m_emb,
            cover_cache_dir=args.cover_cache,
            cover_max_dim=max(100, int(args.cover_max_dim or 600)),
            skip_covers=bool(args.skip_covers),
            overwrite=bool(args.overwrite),
            limit=int(args.limit or 0),
            workers=max(1, min(int(args.workers or 8), 12)),
            emit=emit_e,
        )
        if log_fh_e is not None:
            log_fh_e.close()
        conn.close()
        return

    if not args.music_dir.is_dir():
        print(f"Папка не найдена: {args.music_dir}", file=sys.stderr)
        raise SystemExit(1)

    m = import_mutagen()
    write_tags = not (args.dry_run or args.no_write_tags)
    if write_tags and m is None:
        print(
            "Ошибка: для записи тегов в аудиофайлы нужна библиотека mutagen.\n"
            "Варианты:\n"
            "  1) Установить: pip install mutagen\n"
            "  2) Или запустить только в SQLite: --no-write-tags (или --dry-run)",
            file=sys.stderr,
        )
        raise SystemExit(1)

    if args.sources.strip().lower() == "all":
        enabled = set(ALL_SOURCES)
    else:
        enabled = {s.strip().lower() for s in args.sources.split(",") if s.strip()}

    discogs_token = (args.discogs_token or "").strip()
    if not discogs_token:
        token_file = Path("local-data/secrets/.discogs-token")
        if not token_file.is_file():
            token_file = Path("target/music-export/.discogs-token")
        if token_file.is_file():
            for line in token_file.read_text(encoding="utf-8", errors="replace").splitlines():
                stripped = line.strip()
                if stripped and not stripped.startswith("#"):
                    discogs_token = stripped
                    break
    if not discogs_token:
        enabled.discard("discogs")

    deezer = DeezerClient() if "deezer" in enabled else None
    vocadb = VocaDbFamilyClient("vocadb", VOCADB_API) if "vocadb" in enabled else None
    utaitedb = VocaDbFamilyClient("utaitedb", UTAITEDB_API) if "utaitedb" in enabled else None
    touhoudb = VocaDbFamilyClient("touhoudb", TOUHOUDB_API) if "touhoudb" in enabled else None
    mb = MusicBrainzClient() if "musicbrainz" in enabled else None
    lb = ListenBrainzClient() if "listenbrainz" in enabled else None
    itunes = ItunesClient() if "itunes" in enabled else None
    wikidata = WikidataClient() if "wikidata" in enabled else None
    discogs = DiscogsClient(discogs_token) if ("discogs" in enabled and discogs_token) else None
    cover_limiter = RateLimiter(0.5)

    scan_cache = load_scan_cache(args.scan_cache)
    all_files = sorted(p for p in args.music_dir.rglob("*") if p.is_file() and p.suffix.lower() in SUPPORTED_EXTS)
    files = select_diverse_files(all_files, scan_cache, args.limit) if args.sample_diverse else all_files

    active_names = sorted(enabled)
    workers = max(1, min(int(args.workers or 1), 12))
    log_lock = threading.Lock()
    log_fh = None
    if args.log_file:
        args.log_file.parent.mkdir(parents=True, exist_ok=True)
        log_fh = args.log_file.open("a", encoding="utf-8", buffering=1)

    def emit(msg: str, *, err: bool = False) -> None:
        with log_lock:
            stream = sys.stderr if err else sys.stdout
            print(msg, file=stream, flush=True)
            if log_fh is not None:
                log_fh.write(msg + "\n")
                log_fh.flush()

    emit(f"Найдено аудиофайлов: {len(all_files)} | к обработке: {len(files)} | потоков: {workers} | база: {db_path}")
    emit(f"Источники ({len(active_names)}): {', '.join(active_names)}")
    if m is None:
        emit("Режим без mutagen: теги читаются из local-scan-cache.json / ffprobe (только SQLite).")
    if not discogs_token:
        emit("Discogs отключён (опционально: задайте DISCOGS_TOKEN для глубоких андерграунд-стилей).")

    db_lock = threading.Lock()
    key_locks_guard = threading.Lock()
    key_locks: dict[str, threading.Lock] = {}
    stats_lock = threading.Lock()
    stop_event = threading.Event()

    def get_key_lock(key: str) -> threading.Lock:
        with key_locks_guard:
            lk = key_locks.get(key)
            if lk is None:
                lk = threading.Lock()
                key_locks[key] = lk
            return lk

    def db_get_artist_cache(a_key: str, source: str) -> Any | None:
        with db_lock:
            return get_artist_cache(conn, a_key, source)

    def db_set_artist_cache(a_key: str, source: str, a_name: str, payload: Any) -> None:
        with db_lock:
            set_artist_cache(conn, a_key, source, a_name, payload)
            conn.commit()

    def db_get_album_cache(c_key: str) -> Any | None:
        with db_lock:
            return get_album_cache(conn, c_key)

    def db_set_album_cache(c_key: str, payload: Any) -> None:
        with db_lock:
            set_album_cache(conn, c_key, payload)
            conn.commit()

    # Filter pending tracks upfront so progress percentages and ETA are accurate.
    pending: list[tuple[Path, dict[str, Any] | None]] = []
    with db_lock:
        for p in files:
            if args.limit and len(pending) >= args.limit:
                break
            p_str = str(p)
            ex = conn.execute("SELECT * FROM tracks WHERE path = ?", (p_str,)).fetchone()
            if ex and not args.overwrite and (not write_tags or ex["tags_written"]):
                done_prev = set(json.loads(ex["sources_done_json"] or "[]"))
                if "cascade_v2" in done_prev:
                    continue
            pending.append((p, dict(ex) if ex else None))

    total_pending = len(pending)
    if total_pending == 0:
        emit("Все выбранные треки уже обработаны (cascade_v2).")
        print_stats(conn)
        if log_fh is not None:
            log_fh.close()
        conn.close()
        return

    emit(f"Треков в очереди (пропущено уже готовых): {total_pending} / {len(files)}")

    started_at = time.monotonic()
    processed = 0
    written_count = 0
    covers_embedded = 0
    errors_count = 0
    source_hits: Counter[str] = Counter()

    def record_tag(
        pending_tags: list[tuple[str, int, str, str]],
        weighted_tags: list[tuple[str, int, str, str]],
        tag: str,
        weight: int,
        source: str,
        category: str = "",
    ) -> None:
        clean = (tag or "").strip()
        if not clean:
            return
        w = max(1, int(weight or 1))
        cat = category or ""
        pending_tags.append((clean, w, source, cat))
        weighted_tags.append((clean, w, source, cat))

    def process_one(item: tuple[Path, dict[str, Any] | None]) -> None:
        nonlocal processed, written_count, covers_embedded, errors_count
        if stop_event.is_set():
            return
        path, existing = item
        path_str = str(path)
        try:
            meta = read_local_tags(path, m, scan_cache)
            artist = (meta["artist"] or "").strip()
            title_raw = (meta["title"] or "").strip()
            if not title_raw:
                return
            artist_variants = clean_artist_variants(artist)
            primary_artist = artist_variants[0] if artist_variants else artist
            artist_key = norm_key(primary_artist)
            clean_title = clean_title_for_query(title_raw, artist)
            duration = meta["duration"]

            date = extract_date(existing["date"] if existing else None) or extract_date(meta["date"])
            genre = (existing["genre"] if existing else None) or ((meta["genre"] or "").strip() or None)
            mbid_rec = existing["mbid_recording"] if existing else None
            mbid_rel = existing["mbid_release"] if existing else None
            mbid_art = existing["mbid_artist"] if existing else None
            dz_track_id = existing["deezer_track_id"] if existing else None
            dz_artist_id = existing["deezer_artist_id"] if existing else None
            voca_song_id = existing["vocadb_song_id"] if existing else None
            cover_url = existing["cover_url"] if existing else None
            cover_mime = existing["cover_mime"] if existing else None
            cover_source = existing["cover_source"] if existing else None
            cover_done = bool(existing["cover_embedded"]) if existing else bool(meta["has_cover"])
            caa_rel_mbid = None
            wikidata_qid = None

            pending_tags: list[tuple[str, int, str, str]] = []
            weighted_tags: list[tuple[str, int, str, str]] = []
            pending_sim_artists: list[tuple[str, str, list[tuple[str, float, str | None]]]] = []
            pending_sim_tracks: list[tuple[str, str, float]] = []
            hit_sources: list[str] = []
            local_hits: Counter[str] = Counter()

            def run_vocadb_pass(include_song: bool = True) -> None:
                nonlocal voca_song_id, date, cover_url, cover_source
                if not vocadb:
                    return
                if include_song:
                    vhit = vocadb.lookup_song(artist_variants, clean_title, duration)
                    if vhit:
                        voca_song_id = vhit.get("song_id")
                        hit_sources.append("vocadb")
                        local_hits["vocadb"] += 1
                        if not date and vhit.get("date"):
                            date = vhit["date"]
                        if not cover_url and vhit.get("cover_url"):
                            cover_url = vhit["cover_url"]
                            cover_source = "vocadb"
                        for tname, cnt, cat in vhit.get("tags") or []:
                            record_tag(pending_tags, weighted_tags, tname, cnt, "vocadb_song", cat)
                if artist_variants:
                    with get_key_lock(f"vocadb_artist:{artist_key}"):
                        va = db_get_artist_cache(artist_key, "vocadb_artist")
                        if va is None:
                            va = vocadb.lookup_artist(artist_variants) or {}
                            db_set_artist_cache(artist_key, "vocadb_artist", primary_artist, va)
                    if isinstance(va, dict) and va.get("tags"):
                        if "vocadb" not in hit_sources:
                            hit_sources.append("vocadb_artist")
                        local_hits["vocadb_artist"] += 1
                        for tname, cnt, cat in va["tags"]:
                            record_tag(pending_tags, weighted_tags, tname, cnt, "vocadb_artist", cat)

            def run_utaitedb_pass(include_song: bool = True) -> None:
                nonlocal voca_song_id, date, cover_url, cover_source
                if not utaitedb:
                    return
                if include_song:
                    uhit = utaitedb.lookup_song(artist_variants, clean_title, duration)
                    if uhit:
                        hit_sources.append("utaitedb")
                        local_hits["utaitedb"] += 1
                        if not voca_song_id:
                            voca_song_id = uhit.get("song_id")
                        if not date and uhit.get("date"):
                            date = uhit["date"]
                        if not cover_url and uhit.get("cover_url"):
                            cover_url = uhit["cover_url"]
                            cover_source = "utaitedb"
                        for tname, cnt, cat in uhit.get("tags") or []:
                            record_tag(pending_tags, weighted_tags, tname, cnt, "utaitedb_song", cat)
                if artist_variants:
                    with get_key_lock(f"utaitedb_artist:{artist_key}"):
                        ua = db_get_artist_cache(artist_key, "utaitedb_artist")
                        if ua is None:
                            ua = utaitedb.lookup_artist(artist_variants) or {}
                            db_set_artist_cache(artist_key, "utaitedb_artist", primary_artist, ua)
                    if isinstance(ua, dict) and ua.get("tags"):
                        if "utaitedb" not in hit_sources:
                            hit_sources.append("utaitedb_artist")
                        local_hits["utaitedb_artist"] += 1
                        for tname, cnt, cat in ua["tags"]:
                            record_tag(pending_tags, weighted_tags, tname, cnt, "utaitedb_artist", cat)

            def run_touhoudb_pass() -> None:
                nonlocal date, cover_url, cover_source
                if not touhoudb:
                    return
                thit = touhoudb.lookup_song(artist_variants, clean_title, duration)
                if thit:
                    hit_sources.append("touhoudb")
                    local_hits["touhoudb"] += 1
                    if not date and thit.get("date"):
                        date = thit["date"]
                    if not cover_url and thit.get("cover_url"):
                        cover_url = thit["cover_url"]
                        cover_source = "touhoudb"
                    for tname, cnt, cat in thit.get("tags") or []:
                        record_tag(pending_tags, weighted_tags, tname, cnt, "touhoudb_song", cat)

            # --- 1. Deezer ---
            if deezer:
                dz_hit = deezer.search_track(artist_variants, clean_title, duration)
                if dz_hit:
                    dz_track_id = dz_hit.get("track_id")
                    dz_artist_id = dz_hit.get("artist_id")
                    hit_sources.append("deezer")
                    local_hits["deezer"] += 1
                    if not cover_url and dz_hit.get("album_cover"):
                        cover_url = dz_hit["album_cover"]
                        cover_source = "deezer"
                    alb_id = dz_hit.get("album_id")
                    if alb_id:
                        ckey = f"deezer:album:{alb_id}"
                        with get_key_lock(ckey):
                            alb = db_get_album_cache(ckey)
                            if alb is None:
                                alb = deezer.get_album(int(alb_id)) or {}
                                db_set_album_cache(ckey, alb)
                        if not date and alb.get("release_date"):
                            date = alb["release_date"]
                        if not cover_url and alb.get("cover_url"):
                            cover_url = alb["cover_url"]
                            cover_source = "deezer"
                        for g in alb.get("genres") or []:
                            record_tag(pending_tags, weighted_tags, g, 10, "deezer", "Genres")
                elif artist_variants:
                    with get_key_lock(f"deezer_artist:{artist_key}"):
                        dz_a = db_get_artist_cache(artist_key, "deezer_artist")
                        if dz_a is None:
                            dz_a = deezer.search_artist(artist_variants) or {}
                            db_set_artist_cache(artist_key, "deezer_artist", primary_artist, dz_a)
                    dz_artist_id = dz_a.get("id") if isinstance(dz_a, dict) else None

                if dz_artist_id and primary_artist:
                    with get_key_lock(f"deezer_related:{artist_key}"):
                        rel = db_get_artist_cache(artist_key, "deezer_related")
                        if rel is None:
                            rel = deezer.get_related_artists(int(dz_artist_id))
                            db_set_artist_cache(artist_key, "deezer_related", primary_artist, rel)
                    if rel:
                        pending_sim_artists.append((primary_artist, "deezer", rel))
                        local_hits["deezer_related"] += 1

            # --- 2–4. Immediate VocaDB/UtaiteDB/TouhouDB ONLY for tracks with niche cues ---
            voca_tried = False
            touhou_tried = False
            if has_vocadb_cues(artist, title_raw):
                voca_tried = True
                run_vocadb_pass(include_song=True)
                run_utaitedb_pass(include_song=True)
            if has_touhou_cues(artist, title_raw):
                touhou_tried = True
                run_touhoudb_pass()

            # --- 5. MusicBrainz (recording) ---
            if mb:
                mb_hit = mb.lookup_recording(artist_variants, clean_title, duration)
                if mb_hit:
                    mbid_rec = mb_hit.get("mbid_recording")
                    mbid_rel = mb_hit.get("mbid_release")
                    mbid_art = mb_hit.get("mbid_artist")
                    hit_sources.append("musicbrainz")
                    local_hits["musicbrainz"] += 1
                    if not date and mb_hit.get("date"):
                        date = mb_hit["date"]
                    for tname, cnt, cat in mb_hit.get("tags") or []:
                        record_tag(pending_tags, weighted_tags, tname, cnt, "musicbrainz_recording", cat)

            # --- 6. ListenBrainz (recording metadata + similar) ---
            got_lb_artist_tags = False
            lb_artist_tags_for_cache: list[tuple[str, int, str]] = []
            if lb and mbid_rec:
                lb_meta = lb.recording_metadata(mbid_rec)
                if lb_meta:
                    hit_sources.append("listenbrainz")
                    local_hits["listenbrainz"] += 1
                    if not date and lb_meta.get("date"):
                        date = lb_meta["date"]
                    if lb_meta.get("caa_release_mbid"):
                        caa_rel_mbid = lb_meta["caa_release_mbid"]
                    if not wikidata_qid and lb_meta.get("wikidata_qid"):
                        wikidata_qid = lb_meta["wikidata_qid"]
                    for tname, cnt, src_label, cat in lb_meta.get("tags") or []:
                        record_tag(pending_tags, weighted_tags, tname, cnt, src_label, cat)
                        if src_label == "listenbrainz_artist":
                            got_lb_artist_tags = True
                            lb_artist_tags_for_cache.append((tname, cnt, cat))

                sim_recs = lb.similar_recordings(mbid_rec)
                if sim_recs:
                    pending_sim_tracks.extend(sim_recs)
                    local_hits["listenbrainz_sim_tracks"] += 1

            # --- 5b. MusicBrainz artist (skipped if LB already gave artist tags & MBID) ---
            if mb and artist_variants:
                if mbid_art and got_lb_artist_tags:
                    with get_key_lock(f"musicbrainz_artist:{artist_key}"):
                        if db_get_artist_cache(artist_key, "musicbrainz_artist") is None:
                            db_set_artist_cache(
                                artist_key,
                                "musicbrainz_artist",
                                primary_artist,
                                {
                                    "mbid_artist": mbid_art,
                                    "tags": lb_artist_tags_for_cache,
                                    "wikidata_qid": wikidata_qid,
                                },
                            )
                else:
                    with get_key_lock(f"musicbrainz_artist:{artist_key}"):
                        mba = db_get_artist_cache(artist_key, "musicbrainz_artist")
                        if mba is None:
                            mba = mb.lookup_artist(artist_variants, mbid_art) or {}
                            db_set_artist_cache(artist_key, "musicbrainz_artist", primary_artist, mba)
                    if isinstance(mba, dict) and mba:
                        if not mbid_art and mba.get("mbid_artist"):
                            mbid_art = mba["mbid_artist"]
                        if not wikidata_qid and mba.get("wikidata_qid"):
                            wikidata_qid = mba["wikidata_qid"]
                        if mba.get("tags"):
                            local_hits["musicbrainz_artist"] += 1
                            if "musicbrainz" not in hit_sources:
                                hit_sources.append("musicbrainz_artist")
                            for tname, cnt, cat in mba["tags"]:
                                record_tag(pending_tags, weighted_tags, tname, cnt, "musicbrainz_artist", cat)

            if lb and mbid_art and primary_artist:
                with get_key_lock(f"listenbrainz_similar:{artist_key}"):
                    lb_sim = db_get_artist_cache(artist_key, "listenbrainz_similar")
                    if lb_sim is None:
                        lb_sim = lb.similar_artists(mbid_art)
                        db_set_artist_cache(artist_key, "listenbrainz_similar", primary_artist, lb_sim)
                if lb_sim:
                    pending_sim_artists.append((primary_artist, "listenbrainz", lb_sim))
                    local_hits["listenbrainz_sim_artists"] += 1

            # --- 7. Cover Art Archive fallback ---
            if "caa" in enabled and not cover_url:
                for rel_id in (caa_rel_mbid, mbid_rel):
                    if not rel_id:
                        continue
                    cover_url = f"{CAA_URL}/{rel_id}/front-500"
                    cover_source = "caa"
                    hit_sources.append("caa")
                    local_hits["caa"] += 1
                    break

            # --- 8. Optional Discogs (rich underground styles/genres/year/cover) ---
            if discogs and (args.force_all_sources or len(weighted_tags) < 3 or not cover_url or not date):
                dg_hit = discogs.lookup(artist_variants, clean_title)
                if dg_hit:
                    hit_sources.append("discogs")
                    local_hits["discogs"] += 1
                    if not date and dg_hit.get("date"):
                        date = dg_hit["date"]
                    if not cover_url and dg_hit.get("cover_url"):
                        cover_url = dg_hit["cover_url"]
                        cover_source = "discogs"
                    for st in dg_hit.get("styles") or []:
                        record_tag(pending_tags, weighted_tags, st, 25, "discogs_style", "Genres")
                    for gn in dg_hit.get("genres") or []:
                        record_tag(pending_tags, weighted_tags, gn, 12, "discogs_genre", "Genres")

            # --- 2–4b. VocaDB/UtaiteDB/TouhouDB fallback only if still zero tags ---
            if not voca_tried and (args.force_all_sources or len(weighted_tags) == 0):
                run_vocadb_pass(include_song=True)
                run_utaitedb_pass(include_song=True)
            if not touhou_tried and (args.force_all_sources or len(weighted_tags) == 0):
                run_touhoudb_pass()

            # --- 9. iTunes fallback ---
            if itunes and (args.force_all_sources or not cover_url or not date or len(weighted_tags) < 1):
                it_hit = itunes.lookup(artist_variants, clean_title, duration)
                if it_hit:
                    hit_sources.append("itunes")
                    local_hits["itunes"] += 1
                    if not date and it_hit.get("date"):
                        date = it_hit["date"]
                    if not cover_url and it_hit.get("cover_url"):
                        cover_url = it_hit["cover_url"]
                        cover_source = "itunes"
                    if it_hit.get("genre"):
                        record_tag(pending_tags, weighted_tags, it_hit["genre"], 8, "itunes", "Genres")

            # --- 10. Wikidata fallback ---
            if wikidata and artist_variants and (args.force_all_sources or len(weighted_tags) < 2):
                with get_key_lock(f"wikidata:{artist_key}"):
                    wd_genres = db_get_artist_cache(artist_key, "wikidata")
                    if wd_genres is None:
                        wd_genres = wikidata.lookup_artist_genres(
                            artist_variants, wikidata_qid=wikidata_qid, mbid_artist=mbid_art
                        )
                        db_set_artist_cache(artist_key, "wikidata", primary_artist, wd_genres)
                if wd_genres:
                    hit_sources.append("wikidata")
                    local_hits["wikidata"] += 1
                    for g in wd_genres:
                        record_tag(pending_tags, weighted_tags, g, 12, "wikidata", "Genres")

            if (args.overwrite or not genre) and weighted_tags:
                candidate = pick_primary_genre(weighted_tags)
                if candidate:
                    genre = candidate

            cover_bytes: bytes | None = None
            if write_tags and not args.skip_covers and cover_url and (args.overwrite or not meta["has_cover"]):
                cover_bytes, cover_mime = download_image(cover_url, cover_limiter)
                if not cover_bytes and cover_source != "caa":
                    for rel_id in (caa_rel_mbid, mbid_rel):
                        if rel_id:
                            alt_url = f"{CAA_URL}/{rel_id}/front-500"
                            cover_bytes, cover_mime = download_image(alt_url, cover_limiter)
                            if cover_bytes:
                                cover_url = alt_url
                                cover_source = "caa"
                                break

            did_write = False
            if write_tags and m is not None and path.suffix.lower() in (".opus", ".flac", ".mp3", ".m4a"):
                did_write = write_base_tags(
                    path,
                    m,
                    date=date,
                    genre=genre,
                    cover_bytes=cover_bytes,
                    cover_mime=cover_mime,
                    overwrite=args.overwrite,
                )

            sources_done = sorted(set(hit_sources) | {"cascade_v2"})
            ts = now_iso()
            with db_lock:
                conn.execute(
                    """
                    INSERT INTO tracks(path, artist, title, album, duration, date, genre, cover_embedded, updated_at)
                    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
                    ON CONFLICT(path) DO UPDATE SET
                      artist = excluded.artist,
                      title = excluded.title,
                      album = excluded.album,
                      duration = excluded.duration,
                      updated_at = excluded.updated_at
                    """,
                    (path_str, artist, title_raw, meta["album"], duration, date, genre, int(cover_done), ts),
                )
                for clean, w, src_name, cat in pending_tags:
                    conn.execute(
                        "INSERT OR REPLACE INTO track_tags(track_path, tag, weight, source, category) VALUES (?, ?, ?, ?, ?)",
                        (path_str, clean, w, src_name, cat),
                    )
                for sim_owner, sim_src, rel_list in pending_sim_artists:
                    store_similar_artists(conn, sim_owner, sim_src, rel_list)
                for sim_a, sim_t, score in pending_sim_tracks:
                    conn.execute(
                        "INSERT OR REPLACE INTO similar_tracks(track_path, similar_artist, similar_title, source, match_score) "
                        "VALUES (?, ?, ?, 'listenbrainz', ?)",
                        (path_str, sim_a, sim_t, score),
                    )
                conn.execute(
                    """
                    UPDATE tracks SET
                      date = ?, genre = ?, mbid_recording = ?, mbid_release = ?, mbid_artist = ?,
                      deezer_track_id = ?, deezer_artist_id = ?, vocadb_song_id = ?,
                      cover_url = ?, cover_mime = ?, cover_source = ?, cover_embedded = ?,
                      sources_done_json = ?, tags_written = ?, updated_at = ?, error = NULL
                    WHERE path = ?
                    """,
                    (
                        date, genre, mbid_rec, mbid_rel, mbid_art,
                        dz_track_id, dz_artist_id, voca_song_id,
                        cover_url, cover_mime, cover_source, int(cover_done or (bool(cover_bytes) and did_write)),
                        json.dumps(sources_done, ensure_ascii=False),
                        int(bool(did_write or (existing and existing["tags_written"]))),
                        ts, path_str,
                    ),
                )
                conn.commit()

            with stats_lock:
                processed += 1
                if did_write:
                    written_count += 1
                if cover_bytes and did_write:
                    covers_embedded += 1
                source_hits.update(local_hits)
                p_now = processed
                elapsed = max(time.monotonic() - started_at, 0.001)
                rate = p_now / elapsed
                eta_min = ((total_pending - p_now) / rate) / 60.0 if rate > 0 else 0.0
                pct = 100.0 * p_now / max(total_pending, 1)

            bits = []
            if genre:
                bits.append(f"genre={genre}")
            if date:
                bits.append(f"date={date}")
            if cover_url:
                bits.append(f"cover={cover_source or 'ok'}")
            if weighted_tags:
                bits.append(f"tags={len(weighted_tags)}")
            src_str = "+".join(dict.fromkeys(hit_sources)) or "miss"
            emit(
                f"[{p_now}/{total_pending} {pct:.1f}% | {rate:.2f} trk/s | ETA {eta_min:.0f}m] "
                f"{artist} — {title_raw} | {src_str} | {', '.join(bits) or 'no new data'}"
            )
        except Exception as exc:
            with db_lock:
                conn.execute(
                    "INSERT INTO tracks(path, error, updated_at) VALUES (?, ?, ?) "
                    "ON CONFLICT(path) DO UPDATE SET error = excluded.error, updated_at = excluded.updated_at",
                    (path_str, str(exc), now_iso()),
                )
                conn.commit()
            with stats_lock:
                processed += 1
                errors_count += 1
            emit(f"[ERR] {path.name}: {exc}", err=True)

    try:
        if workers == 1:
            for item in pending:
                process_one(item)
        else:
            with ThreadPoolExecutor(max_workers=workers) as pool:
                futures = [pool.submit(process_one, item) for item in pending]
                for fut in as_completed(futures):
                    fut.result()
    except KeyboardInterrupt:
        stop_event.set()
        emit("\nОстановлено пользователем. Прогресс сохранён в SQLite.")

    elapsed_total = max(time.monotonic() - started_at, 0.001)
    emit(
        f"\nГотово за {elapsed_total / 60.0:.1f} мин. Обработано: {processed}/{total_pending}, "
        f"ошибок: {errors_count}, обновлено файлов: {written_count}, вшито обложек: {covers_embedded}."
    )
    if source_hits:
        emit("Срабатывания источников: " + ", ".join(f"{k}={v}" for k, v in source_hits.most_common()))
    print_stats(conn)
    if log_fh is not None:
        log_fh.close()
    conn.close()


if __name__ == "__main__":
    main()
