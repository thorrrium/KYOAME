#!/usr/bin/env python3
"""Enrich local audio library metadata via Last.fm, MusicBrainz, and Cover Art Archive.

Stores full weighted tags, release/recording IDs, and similar artists/tracks in a local
SQLite database (default: <music-dir>/metadata.db) for future recommendations ("Моя волна").
Optionally writes base tags (date, genre, embedded cover art) back into audio files via mutagen.

Dependencies:
  - Python 3.10+ stdlib (urllib, sqlite3, json)
  - Optional (required only for writing tags): pip install mutagen

Examples:
  # Initialize database only (offline check):
  python tools/enrich-metadata.py --init-db-only

  # Dry run on 20 tracks (fetch & store in SQLite, do not modify audio files):
  set LASTFM_API_KEY=your_key_here
  python tools/enrich-metadata.py --music-dir F:\\musiclist --limit 20 --dry-run

  # Enrich and embed missing date/genre/cover tags (resumable with Ctrl+C):
  python tools/enrich-metadata.py --music-dir F:\\musiclist
"""

from __future__ import annotations

import argparse
import base64
import json
import os
import re
import sqlite3
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

USER_AGENT = "PSLSVT-SND-MetadataEnricher/1.0 (https://github.com/local/pslsvt-snd)"
LASTFM_URL = "https://ws.audioscrobbler.com/2.0/"
MB_RECORDING_URL = "https://musicbrainz.org/ws/2/recording/"
CAA_URL = "https://coverartarchive.org/release"

SUPPORTED_EXTS = {".opus", ".flac", ".mp3", ".m4a", ".ogg", ".oga"}

# Generic non-genre community tags to skip when choosing the primary embedded `genre`.
NOISE_TAGS = {
    "seen live", "favorites", "favourite", "favourites", "favorite", "my favorite",
    "my favorites", "loved", "awesome", "beautiful", "cool", "best", "good",
    "amazing", "great", "epic", "classic", "recommended", "to listen", "check out",
    "under 2000 listeners", "all", "tracks", "albums", "music", "songs", "spotify",
    "youtube", "soundcloud", "owned", "vinyl", "cd", "digital", "download",
    "heard on pandora", "fip", "discover", "playlist", "listen later",
}

YEAR_RE = re.compile(r"\b(\d{4}(?:-\d{2}(?:-\d{2})?)?)\b")


def now_iso() -> str:
    return datetime.now(timezone.utc).replace(microsecond=0).isoformat()


def norm_key(text: str) -> str:
    return " ".join(re.sub(r"\s+", " ", (text or "").strip().lower()).split())


def guess_artist_title(path: Path) -> tuple[str, str]:
    stem = path.stem
    for sep in (" — ", " – ", " - "):
        if sep in stem:
            left, right = stem.split(sep, 1)
            return left.strip(), right.strip()
    return "", stem.strip()


def primary_artist_name(artist: str) -> str:
    head = re.split(r"\s*(?:,|&|\bfeat\.?\b|\bft\.?\b|\bfeaturing\b|×)\s*", artist, maxsplit=1, flags=re.IGNORECASE)[0]
    return head.strip() or artist.strip()


def pick_primary_genre(weighted_tags: list[tuple[str, int, str]]) -> str | None:
    """Pick the best genre string from weighted (tag, weight, source) tuples."""
    ranked: dict[str, float] = {}
    for tag, weight, source in weighted_tags:
        clean = tag.strip()
        low = clean.lower()
        if not clean or len(clean) < 2 or low in NOISE_TAGS:
            continue
        if re.fullmatch(r"[\d\s\-_/]+", low):
            continue
        src_boost = 1.2 if source == "lastfm_track" else (1.1 if source == "musicbrainz" else 0.85)
        score = max(1, weight) * src_boost
        ranked[low] = ranked.get(low, 0.0) + score
    if not ranked:
        return None
    best_low = max(ranked.items(), key=lambda kv: kv[1])[0]
    # Preserve nicest casing seen.
    for tag, _, _ in weighted_tags:
        if tag.strip().lower() == best_low:
            return tag.strip().title() if tag.strip().islower() else tag.strip()
    return best_low.title()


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
    cover_url TEXT,
    cover_mime TEXT,
    cover_embedded INTEGER NOT NULL DEFAULT 0,
    lastfm_done INTEGER NOT NULL DEFAULT 0,
    mb_done INTEGER NOT NULL DEFAULT 0,
    tags_written INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT,
    error TEXT
);

CREATE TABLE IF NOT EXISTS track_tags (
    track_path TEXT NOT NULL,
    tag TEXT NOT NULL,
    weight INTEGER NOT NULL,
    source TEXT NOT NULL,
    PRIMARY KEY (track_path, tag, source),
    FOREIGN KEY (track_path) REFERENCES tracks(path) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS similar_artists (
    artist TEXT NOT NULL,
    similar_artist TEXT NOT NULL,
    match_score REAL NOT NULL,
    mbid TEXT,
    updated_at TEXT,
    PRIMARY KEY (artist, similar_artist)
);

CREATE TABLE IF NOT EXISTS similar_tracks (
    track_path TEXT NOT NULL,
    similar_artist TEXT NOT NULL,
    similar_title TEXT NOT NULL,
    match_score REAL NOT NULL,
    PRIMARY KEY (track_path, similar_artist, similar_title),
    FOREIGN KEY (track_path) REFERENCES tracks(path) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS artists_cache (
    artist_key TEXT PRIMARY KEY,
    artist_name TEXT,
    top_tags_json TEXT,
    similar_json TEXT,
    updated_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_track_tags_tag ON track_tags(tag);
CREATE INDEX IF NOT EXISTS idx_similar_artists_score ON similar_artists(artist, match_score DESC);
"""


def open_db(db_path: Path) -> sqlite3.Connection:
    db_path.parent.mkdir(parents=True, exist_ok=True)
    conn = sqlite3.connect(str(db_path))
    conn.row_factory = sqlite3.Row
    conn.executescript(SCHEMA_SQL)
    conn.commit()
    return conn


# ---------------------------------------------------------------------------
# HTTP helpers with rate limiting
# ---------------------------------------------------------------------------

class RateLimiter:
    def __init__(self, min_interval_sec: float) -> None:
        self.min_interval = min_interval_sec
        self._last = 0.0

    def wait(self) -> None:
        delta = time.monotonic() - self._last
        if delta < self.min_interval:
            time.sleep(self.min_interval - delta)
        self._last = time.monotonic()


def http_get(
    url: str,
    limiter: RateLimiter | None = None,
    timeout: float = 20.0,
    retries: int = 2,
    accept: str = "application/json",
) -> tuple[bytes | None, str | None, int]:
    """Return (body_bytes, content_type, http_status)."""
    headers = {"User-Agent": USER_AGENT, "Accept": accept}
    for attempt in range(retries + 1):
        if limiter:
            limiter.wait()
        req = urllib.request.Request(url, headers=headers)
        try:
            with urllib.request.urlopen(req, timeout=timeout) as resp:
                return resp.read(), resp.headers.get_content_type(), resp.status
        except urllib.error.HTTPError as err:
            if err.code == 404:
                return None, None, 404
            if err.code in (429, 500, 502, 503, 504) and attempt < retries:
                time.sleep(2.0 * (attempt + 1))
                continue
            return None, None, err.code
        except (urllib.error.URLError, TimeoutError, OSError):
            if attempt < retries:
                time.sleep(1.5 * (attempt + 1))
                continue
            return None, None, 0
    return None, None, 0


def http_get_json(url: str, limiter: RateLimiter) -> tuple[dict[str, Any] | None, int]:
    body, _, status = http_get(url, limiter=limiter, accept="application/json")
    if not body:
        return None, status
    try:
        return json.loads(body.decode("utf-8")), status
    except (UnicodeDecodeError, json.JSONDecodeError):
        return None, status


# ---------------------------------------------------------------------------
# API clients
# ---------------------------------------------------------------------------

class LastFmClient:
    def __init__(self, api_key: str) -> None:
        self.api_key = api_key
        self.limiter = RateLimiter(0.25)

    def _call(self, params: dict[str, str]) -> dict[str, Any] | None:
        query = {"api_key": self.api_key, "format": "json", "autocorrect": "1", **params}
        url = f"{LASTFM_URL}?{urllib.parse.urlencode(query)}"
        data, _ = http_get_json(url, self.limiter)
        if not data or "error" in data:
            return None
        return data

    def track_top_tags(self, artist: str, title: str, limit: int = 15) -> list[tuple[str, int]]:
        data = self._call({"method": "track.getTopTags", "artist": artist, "track": title})
        tags = ((data or {}).get("toptags") or {}).get("tag") or []
        if isinstance(tags, dict):
            tags = [tags]
        result = []
        for item in tags[:limit]:
            name = (item.get("name") or "").strip()
            try:
                count = int(item.get("count") or 0)
            except (TypeError, ValueError):
                count = 0
            if name:
                result.append((name, count))
        return result

    def track_similar(self, artist: str, title: str, limit: int = 10) -> list[tuple[str, str, float]]:
        data = self._call({"method": "track.getSimilar", "artist": artist, "track": title, "limit": str(limit)})
        tracks = ((data or {}).get("similartracks") or {}).get("track") or []
        if isinstance(tracks, dict):
            tracks = [tracks]
        result = []
        for item in tracks[:limit]:
            sim_artist = ((item.get("artist") or {}).get("name") or "").strip()
            sim_title = (item.get("name") or "").strip()
            try:
                match = float(item.get("match") or 0.0)
            except (TypeError, ValueError):
                match = 0.0
            if sim_artist and sim_title:
                result.append((sim_artist, sim_title, match))
        return result

    def artist_top_tags(self, artist: str, limit: int = 15) -> list[tuple[str, int]]:
        data = self._call({"method": "artist.getTopTags", "artist": artist})
        tags = ((data or {}).get("toptags") or {}).get("tag") or []
        if isinstance(tags, dict):
            tags = [tags]
        result = []
        for item in tags[:limit]:
            name = (item.get("name") or "").strip()
            try:
                count = int(item.get("count") or 0)
            except (TypeError, ValueError):
                count = 0
            if name:
                result.append((name, count))
        return result

    def artist_similar(self, artist: str, limit: int = 15) -> list[tuple[str, float, str | None]]:
        data = self._call({"method": "artist.getSimilar", "artist": artist, "limit": str(limit)})
        artists = ((data or {}).get("similarartists") or {}).get("artist") or []
        if isinstance(artists, dict):
            artists = [artists]
        result = []
        for item in artists[:limit]:
            name = (item.get("name") or "").strip()
            mbid = (item.get("mbid") or "").strip() or None
            try:
                match = float(item.get("match") or 0.0)
            except (TypeError, ValueError):
                match = 0.0
            if name:
                result.append((name, match, mbid))
        return result


class MusicBrainzClient:
    def __init__(self) -> None:
        # MusicBrainz policy: at most 1 request per second per IP.
        self.limiter = RateLimiter(1.1)

    def lookup_recording(self, artist: str, title: str, duration_sec: float | None) -> dict[str, Any] | None:
        def esc(s: str) -> str:
            return s.replace('"', r'\"').strip()

        q_parts = [f'recording:"{esc(title)}"']
        if artist:
            q_parts.append(f'artist:"{esc(artist)}"')
        query = " AND ".join(q_parts)
        url = f"{MB_RECORDING_URL}?{urllib.parse.urlencode({'query': query, 'fmt': 'json', 'limit': 5})}"
        data, _ = http_get_json(url, self.limiter)
        recordings = (data or {}).get("recordings") or []
        if not recordings:
            return None

        best = None
        best_score = -1.0
        for rec in recordings:
            score = float(rec.get("score") or 0.0)
            length_ms = rec.get("length")
            if duration_sec and duration_sec > 0 and isinstance(length_ms, (int, float)) and length_ms > 0:
                diff = abs((length_ms / 1000.0) - duration_sec)
                if diff <= 5.0:
                    score += 15.0
                elif diff <= 15.0:
                    score += 5.0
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
        date_match = YEAR_RE.search(earliest_date or "")
        clean_date = date_match.group(1) if date_match else None

        artist_credits = best.get("artist-credit") or []
        mbid_artist = None
        if artist_credits and isinstance(artist_credits[0], dict):
            mbid_artist = ((artist_credits[0].get("artist") or {}).get("id") or None)

        tags = []
        for item in best.get("tags") or []:
            name = (item.get("name") or "").strip()
            try:
                count = int(item.get("count") or 1)
            except (TypeError, ValueError):
                count = 1
            if name and count > 0:
                tags.append((name, count))

        return {
            "mbid_recording": best.get("id"),
            "mbid_release": chosen_release.get("id") if chosen_release else None,
            "mbid_artist": mbid_artist,
            "date": clean_date,
            "tags": tags,
        }

    def fetch_cover(self, mbid_release: str) -> tuple[bytes | None, str | None, str]:
        url = f"{CAA_URL}/{mbid_release}/front-500"
        body, ctype, status = http_get(url, limiter=self.limiter, timeout=25.0, accept="image/jpeg,image/png,*/*")
        if not body or status != 200:
            return None, None, url
        mime = ctype if ctype in ("image/jpeg", "image/png") else ("image/png" if body.startswith(b"\x89PNG") else "image/jpeg")
        return body, mime, url


# ---------------------------------------------------------------------------
# Tag reading & writing via mutagen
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


def read_local_tags(path: Path, m: dict[str, Any]) -> dict[str, Any]:
    info: dict[str, Any] = {
        "artist": "",
        "title": "",
        "album": "",
        "date": "",
        "genre": "",
        "has_cover": False,
        "duration": None,
    }
    ext = path.suffix.lower()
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

    if not info["artist"] or not info["title"]:
        fa, ft = guess_artist_title(path)
        info["artist"] = info["artist"] or fa
        info["title"] = info["title"] or ft
    return info


def write_base_tags(
    path: Path,
    m: dict[str, Any],
    *,
    date: str | None,
    genre: str | None,
    cover_bytes: bytes | None,
    cover_mime: str | None,
    overwrite: bool,
) -> bool:
    """Write date, genre, and optional cover art into the audio file. Returns True if modified."""
    ext = path.suffix.lower()
    changed = False

    if ext == ".opus":
        audio = m["OggOpus"](str(path))
        if date and (overwrite or not audio.get("date")):
            audio["date"] = [date]
            changed = True
        if genre and (overwrite or not audio.get("genre")):
            audio["genre"] = [genre]
            changed = True
        if cover_bytes and (overwrite or not audio.get("metadata_block_picture")):
            pic = m["Picture"]()
            pic.type = 3  # front cover
            pic.mime = cover_mime or "image/jpeg"
            pic.data = cover_bytes
            audio["metadata_block_picture"] = [base64.b64encode(pic.write()).decode("ascii")]
            changed = True
        if changed:
            audio.save()
        return changed

    if ext == ".flac":
        audio = m["FLAC"](str(path))
        if date and (overwrite or not audio.get("date")):
            audio["date"] = [date]
            changed = True
        if genre and (overwrite or not audio.get("genre")):
            audio["genre"] = [genre]
            changed = True
        if cover_bytes and (overwrite or not audio.pictures):
            pic = m["Picture"]()
            pic.type = 3
            pic.mime = cover_mime or "image/jpeg"
            pic.data = cover_bytes
            if overwrite:
                audio.clear_pictures()
            audio.add_picture(pic)
            changed = True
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
            changed = True
        if genre and (overwrite or "TCON" not in id3):
            id3.add(m["TCON"](encoding=3, text=genre))
            changed = True
        if cover_bytes and (overwrite or not any(k.startswith("APIC") for k in id3.keys())):
            if overwrite:
                id3.delall("APIC")
            id3.add(m["APIC"](encoding=3, mime=cover_mime or "image/jpeg", type=3, desc="Cover", data=cover_bytes))
            changed = True
        if changed:
            id3.save(str(path))
        return changed

    if ext == ".m4a":
        audio = m["MP4"](str(path))
        if date and (overwrite or not audio.get("\xa9day")):
            audio["\xa9day"] = [date]
            changed = True
        if genre and (overwrite or not audio.get("\xa9gen")):
            audio["\xa9gen"] = [genre]
            changed = True
        if cover_bytes and (overwrite or not audio.get("covr")):
            fmt = m["MP4Cover"].FORMAT_PNG if cover_mime == "image/png" else m["MP4Cover"].FORMAT_JPEG
            audio["covr"] = [m["MP4Cover"](cover_bytes, imageformat=fmt)]
            changed = True
        if changed:
            audio.save()
        return changed

    return False


# ---------------------------------------------------------------------------
# Main processing loop
# ---------------------------------------------------------------------------

def get_artist_lastfm_cached(
    conn: sqlite3.Connection,
    lfm: LastFmClient,
    artist_name: str,
) -> tuple[list[tuple[str, int]], list[tuple[str, float, str | None]]]:
    key = norm_key(artist_name)
    row = conn.execute(
        "SELECT top_tags_json, similar_json FROM artists_cache WHERE artist_key = ?",
        (key,),
    ).fetchone()
    if row:
        return json.loads(row["top_tags_json"] or "[]"), json.loads(row["similar_json"] or "[]")

    top_tags = lfm.artist_top_tags(artist_name)
    similar = lfm.artist_similar(artist_name)
    ts = now_iso()
    conn.execute(
        """
        INSERT INTO artists_cache(artist_key, artist_name, top_tags_json, similar_json, updated_at)
        VALUES (?, ?, ?, ?, ?)
        ON CONFLICT(artist_key) DO UPDATE SET
          top_tags_json = excluded.top_tags_json,
          similar_json = excluded.similar_json,
          updated_at = excluded.updated_at
        """,
        (key, artist_name, json.dumps(top_tags, ensure_ascii=False), json.dumps(similar, ensure_ascii=False), ts),
    )
    for sim_name, match, mbid in similar:
        conn.execute(
            """
            INSERT INTO similar_artists(artist, similar_artist, match_score, mbid, updated_at)
            VALUES (?, ?, ?, ?, ?)
            ON CONFLICT(artist, similar_artist) DO UPDATE SET
              match_score = excluded.match_score,
              mbid = COALESCE(excluded.mbid, similar_artists.mbid),
              updated_at = excluded.updated_at
            """,
            (artist_name, sim_name, match, mbid, ts),
        )
    return top_tags, similar


def parse_args() -> argparse.Namespace:
    p = argparse.ArgumentParser(
        description="Обогащение метаданных локальной коллекции (Last.fm + MusicBrainz + Cover Art Archive + mutagen)."
    )
    p.add_argument("--music-dir", type=Path, default=Path(r"F:\musiclist"), help="Папка с музыкой (по умолчанию F:\\musiclist)")
    p.add_argument("--db", type=Path, default=None, help="Путь к SQLite-базе (по умолчанию <music-dir>\\metadata.db)")
    p.add_argument("--lastfm-key", default=os.environ.get("LASTFM_API_KEY", ""), help="API-ключ Last.fm (или переменная LASTFM_API_KEY)")
    p.add_argument("--skip-lastfm", action="store_true", help="Не запрашивать Last.fm")
    p.add_argument("--skip-musicbrainz", action="store_true", help="Не запрашивать MusicBrainz")
    p.add_argument("--skip-covers", action="store_true", help="Не скачивать обложки с Cover Art Archive")
    p.add_argument("--dry-run", action="store_true", help="Сохранить данные в SQLite, но не менять аудиофайлы")
    p.add_argument("--no-write-tags", action="store_true", help="Только заполнить SQLite-базу, не писать теги в файлы")
    p.add_argument("--overwrite", action="store_true", help="Перезаписывать уже существующие date/genre/обложки")
    p.add_argument("--limit", type=int, default=0, help="Обработать не более N треков за запуск (0 = все)")
    p.add_argument("--init-db-only", action="store_true", help="Только создать схему SQLite и выйти")
    return p.parse_args()


def main() -> None:
    args = parse_args()
    db_path = args.db or (args.music_dir / "metadata.db")
    conn = open_db(db_path)

    if args.init_db_only:
        tables = [r[0] for r in conn.execute("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name").fetchall()]
        print(f"SQLite DB initialized: {db_path}")
        print(f"Tables: {', '.join(tables)}")
        conn.close()
        return

    if not args.music_dir.is_dir():
        print(f"Папка не найдена: {args.music_dir}", file=sys.stderr)
        raise SystemExit(1)

    m = import_mutagen()
    if m is None:
        print(
            "Ошибка: библиотека mutagen не установлена. Установите её командой:\n"
            "  pip install mutagen",
            file=sys.stderr,
        )
        raise SystemExit(1)

    write_tags = not (args.dry_run or args.no_write_tags)
    use_lastfm = not args.skip_lastfm and bool(args.lastfm_key.strip())
    if not args.skip_lastfm and not args.lastfm_key.strip():
        print(
            "Внимание: LASTFM_API_KEY не задан — пропускаю запросы к Last.fm "
            "(MusicBrainz и Cover Art Archive продолжат работу)."
        )

    lfm = LastFmClient(args.lastfm_key.strip()) if use_lastfm else None
    mb = MusicBrainzClient() if not args.skip_musicbrainz else None

    files = sorted(p for p in args.music_dir.rglob("*") if p.is_file() and p.suffix.lower() in SUPPORTED_EXTS)
    print(f"Найдено аудиофайлов: {len(files)}. База: {db_path}")

    processed = 0
    written_count = 0
    covers_embedded = 0
    for path in files:
        if args.limit and processed >= args.limit:
            break
        path_str = str(path)
        existing = conn.execute("SELECT * FROM tracks WHERE path = ?", (path_str,)).fetchone()
        need_lfm = bool(lfm) and (not existing or not existing["lastfm_done"])
        need_mb = bool(mb) and (not existing or not existing["mb_done"])
        if existing and not need_lfm and not need_mb and (not write_tags or existing["tags_written"]):
            continue

        try:
            meta = read_local_tags(path, m)
            artist = meta["artist"].strip()
            title = meta["title"].strip()
            p_artist = primary_artist_name(artist) if artist else ""
            if not title:
                continue

            date = (existing["date"] if existing else None) or (meta["date"].strip() or None)
            genre = (existing["genre"] if existing else None) or (meta["genre"].strip() or None)
            mbid_rec = existing["mbid_recording"] if existing else None
            mbid_rel = existing["mbid_release"] if existing else None
            mbid_art = existing["mbid_artist"] if existing else None
            cover_url = existing["cover_url"] if existing else None
            cover_mime = existing["cover_mime"] if existing else None
            cover_done = bool(existing["cover_embedded"]) if existing else bool(meta["has_cover"])
            lastfm_done = bool(existing["lastfm_done"]) if existing else False
            mb_done = bool(existing["mb_done"]) if existing else False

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
                (path_str, artist, title, meta["album"], meta["duration"], date, genre, int(cover_done), now_iso()),
            )

            weighted_tags: list[tuple[str, int, str]] = []

            if need_lfm and lfm and p_artist:
                t_tags = lfm.track_top_tags(p_artist, title)
                for tag, weight in t_tags:
                    conn.execute(
                        "INSERT OR REPLACE INTO track_tags(track_path, tag, weight, source) VALUES (?, ?, ?, 'lastfm_track')",
                        (path_str, tag, weight),
                    )
                    weighted_tags.append((tag, weight, "lastfm_track"))

                for sim_a, sim_t, match in lfm.track_similar(p_artist, title):
                    conn.execute(
                        "INSERT OR REPLACE INTO similar_tracks(track_path, similar_artist, similar_title, match_score) VALUES (?, ?, ?, ?)",
                        (path_str, sim_a, sim_t, match),
                    )

                a_tags, _ = get_artist_lastfm_cached(conn, lfm, p_artist)
                for tag, weight in a_tags:
                    conn.execute(
                        "INSERT OR REPLACE INTO track_tags(track_path, tag, weight, source) VALUES (?, ?, ?, 'lastfm_artist')",
                        (path_str, tag, weight),
                    )
                    weighted_tags.append((tag, weight, "lastfm_artist"))
                lastfm_done = True

            cover_bytes = None
            if need_mb and mb:
                mb_hit = mb.lookup_recording(p_artist, title, meta["duration"])
                if mb_hit:
                    mbid_rec = mb_hit["mbid_recording"]
                    mbid_rel = mb_hit["mbid_release"]
                    mbid_art = mb_hit["mbid_artist"]
                    if not date and mb_hit["date"]:
                        date = mb_hit["date"]
                    for tag, weight in mb_hit["tags"]:
                        conn.execute(
                            "INSERT OR REPLACE INTO track_tags(track_path, tag, weight, source) VALUES (?, ?, ?, 'musicbrainz')",
                            (path_str, tag, weight),
                        )
                        weighted_tags.append((tag, weight, "musicbrainz"))
                    if not args.skip_covers and mbid_rel and (args.overwrite or not meta["has_cover"]):
                        cover_bytes, cover_mime, cover_url = mb.fetch_cover(mbid_rel)
                mb_done = True

            # Recompute best genre if missing (or overwriting).
            if (args.overwrite or not genre) and weighted_tags:
                candidate = pick_primary_genre(weighted_tags)
                if candidate:
                    genre = candidate

            did_write = False
            if write_tags and path.suffix.lower() in (".opus", ".flac", ".mp3", ".m4a"):
                did_write = write_base_tags(
                    path,
                    m,
                    date=date,
                    genre=genre,
                    cover_bytes=cover_bytes,
                    cover_mime=cover_mime,
                    overwrite=args.overwrite,
                )
                if did_write:
                    written_count += 1
                if cover_bytes and did_write:
                    cover_done = True
                    covers_embedded += 1

            conn.execute(
                """
                UPDATE tracks SET
                  date = ?, genre = ?, mbid_recording = ?, mbid_release = ?, mbid_artist = ?,
                  cover_url = ?, cover_mime = ?, cover_embedded = ?,
                  lastfm_done = ?, mb_done = ?, tags_written = ?, updated_at = ?, error = NULL
                WHERE path = ?
                """,
                (
                    date, genre, mbid_rec, mbid_rel, mbid_art,
                    cover_url, cover_mime, int(cover_done),
                    int(lastfm_done), int(mb_done), int(did_write or (existing and existing["tags_written"])),
                    now_iso(), path_str,
                ),
            )
            conn.commit()
            processed += 1
            status_bits = []
            if date:
                status_bits.append(f"date={date}")
            if genre:
                status_bits.append(f"genre={genre}")
            if cover_bytes:
                status_bits.append("cover=OK")
            print(f"[{processed}] {artist} — {title} ({', '.join(status_bits) or 'no new data'})")
        except KeyboardInterrupt:
            conn.commit()
            print("\nОстановлено пользователем. Прогресс сохранён в SQLite.")
            break
        except Exception as exc:
            conn.execute(
                "INSERT INTO tracks(path, error, updated_at) VALUES (?, ?, ?) "
                "ON CONFLICT(path) DO UPDATE SET error = excluded.error, updated_at = excluded.updated_at",
                (path_str, str(exc), now_iso()),
            )
            conn.commit()
            print(f"[ERR] {path.name}: {exc}", file=sys.stderr)
            processed += 1

    conn.close()
    print(f"\nГотово. Обработано: {processed}, обновлено файлов: {written_count}, вшито обложек: {covers_embedded}.")


if __name__ == "__main__":
    main()
