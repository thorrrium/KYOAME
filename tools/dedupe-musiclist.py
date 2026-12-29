#!/usr/bin/env python3
"""Safe, reversible duplicate quarantine helper for F:\\musiclist.

Reads target/music-export/local-duplicates.csv and classifies all 44 duplicate groups
into 5 clear buckets:
  - exact             (21 groups, 24 extra copies): same YouTube ID or identical-size/album dupes
  - cross             (9 groups, 9 extra copies):   .mp3 (Yandex) vs .opus (YouTube) pairs
  - youtube_variants  (7 groups, 7 extra copies):   same track with small duration/re-upload diff
  - review            (3 groups, 4 extra copies):   borderline pairs (different album/cut/bitrate)
  - false_positives   (4 full groups + 1 track):    NEVER moved (piano/live/instrumental/feat.)

By default runs in --dry-run mode and touches ZERO files.
With --apply --buckets <list>, moves selected extra copies into
target/music-export/duplicates-quarantine/ preserving relative paths, writes manifest.json
for one-command rollback (--restore), and updates target/music-export/playlists/*.m3u8.
"""

from __future__ import annotations

import argparse
import csv
import json
import shutil
import sys
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

EXACT_GROUPS = {1, 2, 3, 4, 5, 6, 7, 11, 12, 14, 15, 17, 18, 20, 24, 25, 26, 27, 31, 35, 40}
CROSS_GROUPS = {9, 29, 30, 32, 34, 39, 41, 42, 43}
YOUTUBE_VARIANT_GROUPS = {23, 28, 33, 36, 37, 38, 44}
REVIEW_GROUPS = {8, 10, 16}
FALSE_POSITIVE_GROUPS = {13, 19, 21, 22}

# Specific track protected inside group 9 (feat. Travis Barker is a different release).
PROTECTED_SUBSTRINGS = {
    9: "Travis Barker",
}

BUCKET_LABELS = {
    "exact": "Корзина A · 100% технические дубли",
    "cross": "Корзина B · Пары .mp3 (Яндекс) ↔ .opus (YouTube)",
    "youtube_variants": "Корзина C · Перезаливы / сборники (небольшая разница по длине)",
    "review": "Корзина E · Спорные (разные альбомы / версии)",
    "false_positives": "Защищено · НЕ дубли (пиано / лайв / инструментал / feat.)",
}

SAFE_DEFAULT_BUCKETS = ("exact", "cross", "youtube_variants")


def now_iso() -> str:
    return datetime.now(timezone.utc).replace(microsecond=0).isoformat()


def load_groups(csv_path: Path, scan_cache_path: Path | None) -> dict[int, list[dict[str, Any]]]:
    scan_map: dict[str, dict[str, Any]] = {}
    if scan_cache_path and scan_cache_path.is_file():
        try:
            raw = json.loads(scan_cache_path.read_text(encoding="utf-8"))
            if isinstance(raw, list):
                scan_map = {str(r["path"]).lower(): r for r in raw if isinstance(r, dict) and r.get("path")}
        except (OSError, json.JSONDecodeError):
            pass

    groups: dict[int, list[dict[str, Any]]] = {}
    with csv_path.open(encoding="utf-8-sig", newline="") as f:
        for row in csv.DictReader(f):
            gid = int(row["group_id"])
            sc = scan_map.get(row["path"].lower(), {})
            groups.setdefault(gid, []).append({
                "group_id": gid,
                "reason": row.get("reason", ""),
                "recommended_keep": (row.get("recommended_keep") or "").strip().upper() == "YES",
                "format": (row.get("format") or Path(row["path"]).suffix).lower(),
                "duration": float(sc.get("duration") or 0.0),
                "duration_str": row.get("duration", ""),
                "size_kb": int(float(row.get("size_kb") or 0)),
                "artist": row.get("artist", ""),
                "title": row.get("title", ""),
                "album": row.get("album") or sc.get("album") or "",
                "catalog_id": row.get("catalog_id", ""),
                "path": row["path"],
            })
    return groups


def load_playlists(playlists_dir: Path) -> dict[Path, list[str]]:
    result: dict[Path, list[str]] = {}
    if not playlists_dir.is_dir():
        return result
    for pl in sorted(playlists_dir.glob("*.m3u8")):
        lines = pl.read_text(encoding="utf-8").splitlines()
        result[pl] = lines
    return result


def count_playlist_refs(path: str, playlists: dict[Path, list[str]]) -> int:
    target = path.lower()
    return sum(
        1 for lines in playlists.values() for line in lines
        if line.strip() and not line.startswith("#") and line.strip().lower() == target
    )


def choose_keep_and_moves(
    gid: int,
    items: list[dict[str, Any]],
    *,
    prefer: str,
    playlists: dict[Path, list[str]],
) -> tuple[str, dict[str, Any] | None, list[dict[str, Any]], list[dict[str, Any]]]:
    """Return (bucket, keep_item, move_items, protected_items)."""
    if gid in FALSE_POSITIVE_GROUPS:
        return "false_positives", None, [], list(items)

    protected: list[dict[str, Any]] = []
    candidates: list[dict[str, Any]] = []
    guard = PROTECTED_SUBSTRINGS.get(gid)
    for item in items:
        if guard and guard.lower() in Path(item["path"]).name.lower():
            protected.append(item)
        else:
            candidates.append(item)

    if gid in EXACT_GROUPS:
        bucket = "exact"
    elif gid in CROSS_GROUPS:
        bucket = "cross"
    elif gid in YOUTUBE_VARIANT_GROUPS:
        bucket = "youtube_variants"
    elif gid in REVIEW_GROUPS:
        bucket = "review"
    else:
        bucket = "review"

    if len(candidates) <= 1:
        return bucket, candidates[0] if candidates else None, [], protected

    def has_id_suffix(p: str) -> int:
        name = Path(p).stem
        return 1 if ("[" in name and name.endswith("]")) else 0

    def score_item(it: dict[str, Any]) -> tuple[Any, ...]:
        pl_refs = count_playlist_refs(it["path"], playlists)
        has_album = 1 if (it["album"] or "").strip() else 0
        clean_name = 1 if not has_id_suffix(it["path"]) else 0
        if bucket == "cross":
            fmt_pref = 1 if it["format"] == f".{prefer}" else 0
            return (fmt_pref, has_album, clean_name, pl_refs, it["size_kb"])
        if bucket == "exact":
            if gid <= 7:
                # Same YouTube ID: prefer playlist-referenced copy first, then album tag, then clean filename.
                return (pl_refs, has_album, 1 if it["recommended_keep"] else 0, clean_name, it["size_kb"])
            return (has_album, clean_name, pl_refs, 1 if it["recommended_keep"] else 0, it["size_kb"])
        if bucket == "youtube_variants":
            return (has_album, clean_name, pl_refs, it["size_kb"])
        # review: keep the shortest recording first (explicit owner preference)
        dur_key = -it["duration"] if it["duration"] > 0 else -1e9
        return (dur_key, has_album, it["size_kb"], clean_name, pl_refs)

    ranked = sorted(candidates, key=score_item, reverse=True)
    keep = ranked[0]
    moves = ranked[1:]
    return bucket, keep, moves, protected


def relative_under_music_dir(path_str: str, music_dir: Path) -> Path:
    p = Path(path_str)
    try:
        return p.relative_to(music_dir)
    except ValueError:
        return Path(p.name)


def update_playlists_text(
    playlists: dict[Path, list[str]],
    replacements: dict[str, str],
) -> dict[Path, tuple[list[str], int]]:
    """Replace moved paths with kept twin and drop duplicate consecutive/repeated track entries."""
    lower_map = {k.lower(): v for k, v in replacements.items()}
    updates: dict[Path, tuple[list[str], int]] = {}
    for pl_path, lines in playlists.items():
        new_lines: list[str] = []
        seen_tracks: set[str] = set()
        changes = 0
        i = 0
        while i < len(lines):
            line = lines[i]
            if line.startswith("#EXTINF") and i + 1 < len(lines):
                nxt = lines[i + 1].strip()
                mapped = lower_map.get(nxt.lower(), nxt)
                if mapped != nxt:
                    changes += 1
                if mapped.lower() in seen_tracks:
                    # Drop duplicate #EXTINF + path pair.
                    changes += 1
                    i += 2
                    continue
                seen_tracks.add(mapped.lower())
                new_lines.append(line)
                new_lines.append(mapped)
                i += 2
                continue
            stripped = line.strip()
            if stripped and not stripped.startswith("#"):
                mapped = lower_map.get(stripped.lower(), stripped)
                if mapped != stripped:
                    changes += 1
                if mapped.lower() in seen_tracks:
                    changes += 1
                    i += 1
                    continue
                seen_tracks.add(mapped.lower())
                new_lines.append(mapped)
            else:
                new_lines.append(line)
            i += 1
        if changes > 0:
            updates[pl_path] = (new_lines, changes)
    return updates


def restore_from_manifest(manifest_path: Path) -> None:
    if not manifest_path.is_file():
        print(f"Манифест не найден: {manifest_path}", file=sys.stderr)
        raise SystemExit(1)
    data = json.loads(manifest_path.read_text(encoding="utf-8"))
    restored = 0
    missing = 0
    for item in data.get("moved", []):
        src = Path(item["quarantine_path"])
        dst = Path(item["original_path"])
        if not src.exists():
            print(f"[SKIP] Уже нет в карантине: {src}")
            missing += 1
            continue
        dst.parent.mkdir(parents=True, exist_ok=True)
        if dst.exists():
            print(f"[SKIP] Целевой файл уже существует: {dst}")
            missing += 1
            continue
        shutil.move(str(src), str(dst))
        restored += 1

    # Restore original playlist backups if saved.
    for pl_backup in data.get("playlist_backups", []):
        bkp = Path(pl_backup["backup_path"])
        orig = Path(pl_backup["playlist_path"])
        if bkp.is_file():
            shutil.copy2(str(bkp), str(orig))
    print(f"Восстановлено файлов: {restored}, пропущено: {missing}.")


def parse_args() -> argparse.Namespace:
    p = argparse.ArgumentParser(
        description="Безопасный обратимый карантин дублей из F:\\musiclist (по умолчанию --dry-run)."
    )
    p.add_argument("--csv", type=Path, default=Path("target/music-export/local-duplicates.csv"))
    p.add_argument("--scan-cache", type=Path, default=Path("target/music-export/local-scan-cache.json"))
    p.add_argument("--music-dir", type=Path, default=Path(r"F:\musiclist"))
    p.add_argument("--quarantine-dir", type=Path, default=Path("target/music-export/duplicates-quarantine"))
    p.add_argument("--playlists-dir", type=Path, default=Path("target/music-export/playlists"))
    p.add_argument("--prefer", choices=("mp3", "opus"), default="mp3", help="Что оставлять в парах .mp3 ↔ .opus")
    p.add_argument(
        "--buckets",
        default=",".join(SAFE_DEFAULT_BUCKETS),
        help="Корзины для переноса: exact,cross,youtube_variants,review (или 'all'; false_positives всегда защищены)",
    )
    p.add_argument("--dry-run", action="store_true", help="Только показать план, ничего не переносить (режим по умолчанию)")
    p.add_argument("--apply", action="store_true", help="Выполнить обратимый перенос в папку карантина")
    p.add_argument("--restore", action="store_true", help="Вернуть все файлы из карантина обратно по manifest.json")
    return p.parse_args()


def main() -> None:
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    if hasattr(sys.stderr, "reconfigure"):
        sys.stderr.reconfigure(encoding="utf-8", errors="replace")

    args = parse_args()
    manifest_path = args.quarantine_dir / "manifest.json"
    if args.restore:
        restore_from_manifest(manifest_path)
        return

    if not args.csv.is_file():
        print(f"Не найден файл отчёта дублей: {args.csv}", file=sys.stderr)
        raise SystemExit(1)

    if args.buckets.strip().lower() == "all":
        selected_buckets = {"exact", "cross", "youtube_variants", "review"}
    else:
        selected_buckets = {b.strip().lower() for b in args.buckets.split(",") if b.strip()}
    selected_buckets.discard("false_positives")

    groups = load_groups(args.csv, args.scan_cache)
    playlists = load_playlists(args.playlists_dir)

    by_bucket: dict[str, list[tuple[int, dict[str, Any] | None, list[dict[str, Any]], list[dict[str, Any]]]]] = {
        "exact": [],
        "cross": [],
        "youtube_variants": [],
        "review": [],
        "false_positives": [],
    }
    for gid, items in sorted(groups.items()):
        bucket, keep, moves, protected = choose_keep_and_moves(gid, items, prefer=args.prefer, playlists=playlists)
        by_bucket[bucket].append((gid, keep, moves, protected))

    print(f"Всего групп в отчёте: {len(groups)} | режим: {'APPLY (перенос)' if args.apply else 'DRY-RUN (только просмотр)'}")
    print(f"Приоритет формата в парах .mp3 ↔ .opus: .{args.prefer}")
    print(f"Выбранные корзины для переноса: {', '.join(sorted(selected_buckets))}\n")

    planned_moves: list[tuple[int, str, dict[str, Any], dict[str, Any]]] = []
    replacements: dict[str, str] = {}

    g09_protected = sum(len(pr) for g, _, _, pr in by_bucket["cross"] if g in PROTECTED_SUBSTRINGS)
    for b_key in ("exact", "cross", "youtube_variants", "review", "false_positives"):
        entries = by_bucket[b_key]
        move_count = sum(len(m) for _, _, m, _ in entries)
        prot_count = sum(len(pr) for _, _, _, pr in entries)
        mb = sum(it["size_kb"] for _, _, m, _ in entries for it in m) / 1024.0
        mark = " [К ПЕРЕНОСУ]" if b_key in selected_buckets else (" [ЗАЩИЩЕНО]" if b_key == "false_positives" else " [ПРОПУСК]")
        if b_key == "false_positives":
            print(f"=== {BUCKET_LABELS[b_key]}: {len(entries)} полных групп ({prot_count} файлов) + {g09_protected} трек из G09{mark} ===")
        else:
            print(f"=== {BUCKET_LABELS[b_key]}: {len(entries)} групп / {move_count} лишних файлов (~{mb:.1f} МБ){mark} ===")

        for gid, keep, moves, protected in entries:
            if b_key == "false_positives":
                for pr in protected:
                    print(f"  G{gid:02d} [НЕ ТРОГАЕМ] {pr['format']} {pr['duration_str']} {pr['size_kb']}KB | {pr['artist']} — {pr['title']} | {pr['album'] or '-'}")
                continue
            if keep:
                print(f"  G{gid:02d} [ОСТАВИТЬ] {keep['format']} {keep['duration_str']} {keep['size_kb']:5d}KB alb={keep['album']!r} | {Path(keep['path']).name}")
            for mv in moves:
                action_tag = "ПЕРЕНЕСТИ" if b_key in selected_buckets else "ПРОПУСК"
                print(f"       [{action_tag}] {mv['format']} {mv['duration_str']} {mv['size_kb']:5d}KB alb={mv['album']!r} | {Path(mv['path']).name}")
                if b_key in selected_buckets and keep:
                    planned_moves.append((gid, b_key, keep, mv))
                    replacements[mv["path"]] = keep["path"]
            for pr in protected:
                print(f"       [НЕ ТРОГАЕМ] {pr['format']} {pr['duration_str']} {pr['size_kb']:5d}KB alb={pr['album']!r} | {Path(pr['path']).name}")
        print()

    pl_updates = update_playlists_text(playlists, replacements)
    total_mb = sum(mv["size_kb"] for _, _, _, mv in planned_moves) / 1024.0
    print(f"Итого по выбранным корзинам: к переносу {len(planned_moves)} файлов (~{total_mb:.1f} МБ).")
    print(f"Плейлистов .m3u8 к обновлению: {len(pl_updates)}")
    for pl_path, (_, chg) in pl_updates.items():
        print(f"  - {pl_path.name}: {chg} правок")

    if not args.apply:
        print("\nDRY-RUN: ни один файл не перемещён и не изменён.")
        return

    args.quarantine_dir.mkdir(parents=True, exist_ok=True)
    backup_dir = args.quarantine_dir / "playlists-backup"
    backup_dir.mkdir(parents=True, exist_ok=True)

    moved_records: list[dict[str, Any]] = []
    for gid, bucket, keep, mv in planned_moves:
        src = Path(mv["path"])
        if not src.exists():
            print(f"[SKIP] Файл не найден: {src}")
            continue
        rel = relative_under_music_dir(mv["path"], args.music_dir)
        dst = args.quarantine_dir / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.move(str(src), str(dst))
        moved_records.append({
            "group_id": gid,
            "bucket": bucket,
            "original_path": str(src),
            "quarantine_path": str(dst),
            "kept_path": keep["path"],
            "size_kb": mv["size_kb"],
        })

    pl_backups: list[dict[str, str]] = []
    for pl_path, (new_lines, _) in pl_updates.items():
        bkp = backup_dir / pl_path.name
        if not bkp.exists():
            shutil.copy2(str(pl_path), str(bkp))
        pl_backups.append({"playlist_path": str(pl_path), "backup_path": str(bkp)})
        pl_path.write_text("\n".join(new_lines) + "\n", encoding="utf-8")

    manifest = {
        "created_at": now_iso(),
        "music_dir": str(args.music_dir),
        "buckets": sorted(selected_buckets),
        "prefer": args.prefer,
        "moved": moved_records,
        "playlist_backups": pl_backups,
    }
    manifest_path.write_text(json.dumps(manifest, ensure_ascii=False, indent=2), encoding="utf-8")
    print(f"\nГотово: перенесено {len(moved_records)} файлов в {args.quarantine_dir}")
    print(f"Откат одной командой: python tools/dedupe-musiclist.py --restore")


if __name__ == "__main__":
    main()
