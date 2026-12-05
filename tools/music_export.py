"""Export saved music metadata from Yandex Music and YouTube Music."""

import argparse
import json
import os
from pathlib import Path
import re
import sys
import time
from urllib.parse import urlsplit
import webbrowser


def field(item, *names):
    for name in names:
        value = item.get(name) if isinstance(item, dict) else getattr(item, name, None)
        if value is not None:
            return value
    return None


def count(value):
    if isinstance(value, int):
        return value
    if isinstance(value, str):
        return int(value) if value.isdecimal() else None
    return None


def fetch(action):
    for attempt in range(3):
        try:
            return action()
        except Exception:
            if attempt == 2:
                raise
            time.sleep(2 ** attempt)


def track(service, item, details=None, release=None):
    details = details or item
    identifier = (field(item, 'id', 'videoId', 'video_id', 'entityId')
                  or field(details, 'id'))
    identifier = str(identifier) if identifier is not None else None
    album = release or field(details, 'album')
    if album is None:
        albums = field(details, 'albums') or []
        album = albums[0] if albums else None
    album_id = field(item, 'albumId', 'album_id') or field(album, 'id')
    url = None
    if identifier and service == 'yandex':
        base = 'https://music.yandex.ru'
        url = f'{base}/track/{identifier}'
        if album_id:
            url = f'{base}/album/{album_id}/track/{identifier}'
    if identifier and service == 'youtube' and field(item, 'videoId', 'video_id'):
        url = f'https://music.youtube.com/watch?v={identifier}'
    duration = field(details, 'duration_seconds')
    milliseconds = field(details, 'duration_ms')
    if duration is None and milliseconds is not None:
        duration = milliseconds / 1000
    length = field(details, 'length')
    if duration is None and isinstance(length, str) and re.fullmatch(r'\d+(?::\d{2}){1,2}', length):
        duration = sum(int(part) * 60 ** index for index, part in enumerate(reversed(length.split(':'))))
    return {
        'source_id': identifier,
        'title': field(details, 'title'),
        'artists': [name for artist in field(details, 'artists') or []
                    if (name := field(artist, 'name'))],
        'album': field(album, 'name', 'title'),
        'album_id': str(album_id) if album_id is not None else None,
        'duration_seconds': duration,
        'url': url,
        'type': field(details, 'videoType', 'video_type'),
        'available': field(details, 'isAvailable', 'available'),
    }


class Catalog:
    def __init__(self, output):
        self.output = output
        self.data = {'schema_version': 1, 'tracks': {}, 'collections': {}, 'sources': {}}

    def save(self):
        self.output.parent.mkdir(parents=True, exist_ok=True)
        pending = self.output.with_suffix(self.output.suffix + '.tmp')
        pending.write_text(json.dumps(self.data, ensure_ascii=False, indent=2) + '\n', 'utf-8')
        pending.replace(self.output)

    def record(self, service, key, title, kind, entries, expected=None, url=None):
        positions = []
        for index, metadata in enumerate(entries, 1):
            identifier = metadata['source_id']
            track_key = f'{service}:{identifier}' if identifier else f'{service}:{key}:{index}'
            record = self.data['tracks'].setdefault(track_key, {'source': service, **metadata})
            for name, value in metadata.items():
                if record[name] in (None, '', []) and value not in (None, '', []):
                    record[name] = value
            positions.append({'position': index, 'track': track_key})
        self.data['collections'][f'{service}:{key}'] = {
            'source': service, 'title': title, 'kind': kind, 'url': url,
            'expected': expected, 'received': len(positions), 'entries': positions,
        }
        if expected is not None and expected != len(positions):
            self.issue(service, key, f'ожидалось {expected}, получено {len(positions)}')

    def issue(self, service, key, message):
        self.data['sources'][service]['issues'].append({'section': key, 'message': message})

    def run(self, service, key, action):
        try:
            result = fetch(action)
            if result is None:
                self.issue(service, key, 'сервис не вернул данные')
            return result
        except Exception as error:
            # HTTP errors can include private request details.
            self.issue(service, key, type(error).__name__)
            return None


def export_youtube(client, catalog):
    service = 'youtube'
    ceiling = 100_000

    def direct(key, title, action):
        result = catalog.run(service, key, action)
        if result is None:
            return
        rows = result['tracks'] if isinstance(result, dict) else result
        expected = count(result.get('trackCount')) if isinstance(result, dict) else None
        if len(rows) >= ceiling:
            catalog.issue(service, key, 'достигнут предел выгрузки')
        catalog.record(service, key, title, key, [track(service, row) for row in rows], expected)

    direct('likes', 'Понравившиеся', lambda: client.get_liked_songs(limit=ceiling))
    direct('library', 'Песни в библиотеке',
           lambda: client.get_library_songs(limit=ceiling, validate_responses=True))
    direct('uploads', 'Загруженные песни', lambda: client.get_library_upload_songs(limit=ceiling))

    playlists = catalog.run(service, 'playlists', lambda: client.get_library_playlists(limit=None))
    for header in playlists or []:
        identifier = header['playlistId']
        if identifier == 'LM':
            continue
        key = f'playlist:{identifier}'
        url = f'https://music.youtube.com/playlist?list={identifier}'
        if identifier.startswith('RDEM'):
            mix = catalog.run(service, key, lambda: client.get_watch_playlist(playlistId=identifier))
            if mix is not None:
                catalog.record(service, key, header['title'], 'mix_snapshot',
                               [track(service, row) for row in mix['tracks']], url=url)
            continue
        playlist = catalog.run(service, key, lambda: client.get_playlist(identifier, limit=None))
        if playlist is not None:
            expected = count(playlist.get('trackCount'))
            if expected is None:
                expected = count(header.get('count'))
            kind = 'mix_snapshot' if identifier.startswith('RDAT') else 'playlist'
            catalog.record(service, key, header['title'], kind,
                           [track(service, row) for row in playlist['tracks']], expected,
                           url)

    albums = catalog.run(service, 'albums', lambda: client.get_library_albums(limit=ceiling))
    if albums and len(albums) >= ceiling:
        catalog.issue(service, 'albums', 'достигнут предел выгрузки')
    for header in albums or []:
        identifier = header['browseId']
        key = f'album:{identifier}'
        album = catalog.run(service, key, lambda: client.get_album(identifier))
        if album is not None:
            release = {'name': album['title'], 'id': identifier}
            rows = [track(service, row, release=release) for row in album['tracks']]
            catalog.record(service, key, album['title'], 'album',
                           rows, count(album.get('trackCount')),
                           f'https://music.youtube.com/browse/{identifier}')


def export_yandex(client, catalog):
    service = 'yandex'

    def get_details(rows, key):
        result = {}
        identifiers = list(dict.fromkeys(str(row.id) for row in rows))
        for index in range(0, len(identifiers), 100):
            batch = identifiers[index:index + 100]
            details = catalog.run(service, f'{key}:{index + 1}', lambda: client.tracks(batch))
            for item in details or []:
                result[str(item.id)] = item
        missing = len(set(identifiers) - result.keys())
        if missing:
            catalog.issue(service, key, f'нет метаданных для {missing} ID')
        return result

    likes = catalog.run(service, 'likes', client.users_likes_tracks)
    if likes is not None:
        details = get_details(likes.tracks, 'likes')
        catalog.record(service, 'likes', 'Мне нравится', 'likes',
                       [track(service, row, details.get(str(row.id))) for row in likes.tracks])

    owned = catalog.run(service, 'owned_playlists', client.users_playlists_list)
    saved = catalog.run(service, 'saved_playlists', client.users_likes_playlists)
    visited = set()
    headers = [(header, client.account_uid) for header in owned or []]
    headers.extend((entry.playlist, None) for entry in saved or [])
    for header, fallback_owner in headers:
        if header is None:
            catalog.issue(service, 'saved_playlists', 'плейлист недоступен')
            continue
        owner_id = field(header.owner, 'uid') or fallback_owner
        identifier = field(header, 'playlist_uuid')
        has_owner_and_kind = owner_id is not None and header.kind is not None
        key = (f'playlist:{owner_id}:{header.kind}' if has_owner_and_kind
               else f'playlist:{identifier}')
        if key in visited:
            continue
        visited.add(key)
        if has_owner_and_kind:
            playlist = catalog.run(service, key, lambda: client.users_playlists(header.kind, owner_id))
        elif identifier:
            playlist = catalog.run(service, key, lambda: client.playlist(identifier))
        else:
            catalog.issue(service, key, 'нет ID плейлиста')
            continue
        if playlist is not None:
            rows = []
            for item in playlist.tracks or []:
                details = item.track
                rows.append(track(service, item, details))
            url = f'https://music.yandex.ru/playlists/{identifier}' if identifier else None
            catalog.record(service, key, playlist.title, 'playlist', rows, playlist.track_count, url)

    albums = catalog.run(service, 'albums', client.users_likes_albums)
    for entry in albums or []:
        identifier = field(entry, 'album_id') or field(entry.album, 'id')
        if identifier is None:
            catalog.issue(service, 'albums', 'альбом недоступен')
            continue
        key = f'album:{identifier}'
        album = catalog.run(service, key, lambda: client.albums_with_tracks(identifier))
        if album is not None:
            rows = [track(service, row, release=album)
                    for volume in album.volumes or [] for row in volume]
            catalog.record(service, key, album.title, 'album', rows, album.track_count,
                           f'https://music.yandex.ru/album/{identifier}')

    rows = []
    page = 0
    total = None
    while True:
        clips = catalog.run(service, f'clips:{page}', lambda: client.users_likes_clips(page=page))
        if clips is None:
            break
        items = clips.clips or []
        total = field(clips.pager, 'total')
        if clips.pager is not None and clips.pager.page != page:
            catalog.issue(service, 'clips', 'сервис повторил страницу клипов')
            break
        for clip in items:
            metadata = track(service, clip)
            identifier = clip.clip_id
            if identifier is not None:
                metadata['source_id'] = f'clip:{identifier}'
            metadata['type'] = 'clip'
            metadata['duration_seconds'] = clip.duration
            rows.append(metadata)
        if not items or (total is not None and len(rows) >= total):
            break
        if clips.pager is None:
            if len(items) >= 100:
                catalog.issue(service, 'clips', 'сервис не указал число страниц')
            break
        page += 1
    if rows or clips is not None:
        catalog.record(service, 'clips', 'Понравившиеся клипы', 'clips', rows, total)


def yandex_client():
    from yandex_music import Client

    def show_code(code):
        print(f'Яндекс: откройте {code.verification_url} и введите код {code.user_code}.', flush=True)
        webbrowser.open(code.verification_url)

    token = os.environ.get('YANDEX_MUSIC_TOKEN')
    if not token:
        token = Client().device_auth(on_code=show_code, timeout=300).access_token
    return Client(token).init()


def youtube_client(auth):
    from ytmusicapi import YTMusic

    return YTMusic(str(auth))


def parse_youtube_headers(raw_headers):
    from ytmusicapi.helpers import initialize_headers

    required = ('cookie', 'authorization', 'x-goog-authuser')
    if not raw_headers.strip():
        raise ValueError('В буфере обмена нет текста.')
    raw_headers = raw_headers.lstrip('\ufeff \t\r\n')
    fetch_headers = re.search(r'''["']?\bheaders["']?\s*:\s*(?=\{)''', raw_headers)
    if raw_headers.startswith('{'):
        try:
            har = json.loads(raw_headers)
        except json.JSONDecodeError:
            raise ValueError('В буфере неполный HAR.') from None
        headers = {}
        for entry in reversed(har.get('log', {}).get('entries', [])):
            request = entry.get('request', {})
            url = urlsplit(request.get('url', ''))
            if (url.hostname != 'music.youtube.com' or url.path != '/youtubei/v1/browse'
                    or request.get('method') != 'POST'):
                continue
            candidate = {row['name'].lower(): row['value'] for row in request.get('headers', [])}
            if not candidate.get('cookie'):
                candidate['cookie'] = '; '.join(f'{row["name"]}={row["value"]}'
                                                  for row in request.get('cookies', []))
            if sum(bool(candidate.get(name)) for name in required) > sum(
                    bool(headers.get(name)) for name in required):
                headers = candidate
        if not headers:
            raise ValueError('В HAR нет данных входа из запросов browse. Проверь вариант «с конфиденциальными данными».')
    elif fetch_headers:
        request_url = re.search(r'''\bfetch\(\s*(["'])(https://[^"']+)\1''', raw_headers)
        if not request_url or urlsplit(request_url[2]).hostname != 'music.youtube.com':
            raise ValueError('Скопированный запрос не ведёт на music.youtube.com.')
        try:
            values, _ = json.JSONDecoder().raw_decode(raw_headers[fetch_headers.end():].lstrip())
        except json.JSONDecodeError:
            raise ValueError('Браузер скопировал заголовки в неизвестном формате.') from None
        headers = {name.lower(): value for name, value in values.items()}
    else:
        headers = {}
        names = {*required, 'origin', 'x-origin', 'referer'}
        lines = [line.strip() for line in raw_headers.splitlines() if line.strip()]
        for index, line in enumerate(lines):
            name, separator, value = line.partition(':')
            name = name.strip().lower()
            if name in names:
                if separator and value.strip():
                    headers[name] = value.strip()
                elif index + 1 < len(lines):
                    headers[name] = lines[index + 1]
        origin = headers.get('origin') or headers.get('x-origin') or headers.get('referer', '')
        if urlsplit(origin).hostname != 'music.youtube.com':
            raise ValueError('В буфере нет запроса music.youtube.com.')
    missing = [name for name in required if not headers.get(name)]
    if missing:
        raise ValueError('В запросе нет полей: ' + ', '.join(missing) + '.')
    if not re.search(r'(?:^|;\s*)__Secure-3PAPISID=', headers['cookie']):
        raise ValueError('В запросе нет данных активного входа Google.')
    return {**dict(initialize_headers()), **{name: headers[name] for name in required}}


def setup_youtube(auth):
    headers = parse_youtube_headers(sys.stdin.read())
    auth.parent.mkdir(parents=True, exist_ok=True)
    pending = auth.with_suffix(auth.suffix + '.tmp')
    pending.write_text(json.dumps(headers), 'utf-8')
    pending.replace(auth)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, default=Path('target/music-export/music-catalog.json'))
    parser.add_argument('--youtube-auth', type=Path, default=Path('target/music-export/browser.json'))
    parser.add_argument('--source', choices=['all', 'yandex', 'youtube'], default='all')
    parser.add_argument('--resume', action='store_true')
    parser.add_argument('--setup-youtube', action='store_true',
                        help='save YouTube Music request headers from the local clipboard')
    args = parser.parse_args()
    if args.setup_youtube:
        try:
            setup_youtube(args.youtube_auth)
        except ValueError as error:
            print(error)
            return 1
        except OSError:
            print('Не удалось сохранить файл входа YouTube Music.')
            return 1
        print('Вход YouTube Music сохранён локально.')
        return 0
    catalog = Catalog(args.output)
    sources = ['yandex', 'youtube'] if args.source == 'all' else [args.source]
    if args.output.exists():
        if not args.resume:
            parser.error('Файл уже существует. Укажите --resume или новый путь через --output.')
        catalog.data = json.loads(args.output.read_text('utf-8'))
        if catalog.data['schema_version'] != 1:
            parser.error('Этот каталог создан другой версией экспортёра.')
    for service in sources:
        previous = catalog.data['sources'].get(service)
        if previous and previous['status'] == 'complete':
            continue
        for key in ('tracks', 'collections'):
            catalog.data[key] = {item_id: entry for item_id, entry in catalog.data[key].items()
                                 if entry['source'] != service}
        print(f'Выгрузка {service}…', flush=True)
        report = {'status': 'pending', 'issues': []}
        catalog.data['sources'][service] = report
        try:
            if service == 'yandex':
                export_yandex(yandex_client(), catalog)
            elif not args.youtube_auth.is_file():
                catalog.issue(service, 'login', 'нет локального файла авторизации YouTube Music')
            else:
                export_youtube(youtube_client(args.youtube_auth), catalog)
        except Exception as error:
            catalog.issue(service, 'export', type(error).__name__)
        collections = [entry for entry in catalog.data['collections'].values()
                       if entry['source'] == service]
        report['status'] = 'partial' if report['issues'] else 'complete'
        report['collections'] = len(collections)
        report['positions'] = sum(entry['received'] for entry in collections)
        report['unique_tracks'] = sum(entry['source'] == service
                                      for entry in catalog.data['tracks'].values())
        print(f'{service}: {report["unique_tracks"]} записей, {report["collections"]} списков, '
              f'{len(report["issues"])} замечаний.', flush=True)
        catalog.save()
    print(args.output.resolve())
    return int(any(report['issues'] for report in catalog.data['sources'].values()))


if __name__ == '__main__':
    sys.exit(main())
