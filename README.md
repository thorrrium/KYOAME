<div align="center">

<img src="assets/kyoame.svg" width="88" alt="KYŌAME logo" />

# KYŌAME

**響雨 · 狂雨 · キョウアメ**

*A lightweight, native Rust desktop audio player designed in the **ARISETSU** visual system.*

[![Release](https://img.shields.io/github/v/release/thorrrium/KYOAME?style=flat-square&color=3b82ff)](https://github.com/thorrrium/KYOAME/releases/latest)
[![CI](https://img.shields.io/github/actions/workflow/status/thorrrium/KYOAME/ci.yml?branch=main&style=flat-square&label=CI)](https://github.com/thorrrium/KYOAME/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/Rust-1.95%2B-orange?style=flat-square&logo=rust)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20Linux-555?style=flat-square)](https://github.com/thorrrium/KYOAME/releases)
[![Themes](https://img.shields.io/badge/ARISETSU-20%20Themes-9d8cff?style=flat-square)](#gallery)

**English** · [Русский](README.ru.md)

<br />

<img src="docs/media/focus-live.gif" width="900" alt="KYŌAME Focus Mode with live spectrum and synced karaoke lyrics" />

</div>

---

**KYŌAME** (from Japanese *Kyōki* — ecstatic joy, and *Ame* — rain: **響雨** *resonating rain* / **狂雨** *mad rain*) is a fast, local-first desktop music player written in pure Rust (`eframe`/`egui` + `wgpu`, `cpal`, `symphonia`, `rubato`, `rusqlite`). Zero Electron, zero browser runtime, lock-free real-time audio, and a sharp CRT/paper aesthetic powered by the **ARISETSU** design system.

## Download

Grab the latest Windows x64 build from **[GitHub Releases](https://github.com/thorrrium/KYOAME/releases/latest)**:

| File | Description |
|---|---|
| `KYOAME-v*-windows-x64.exe` | Standard desktop build. Stores settings, database, and lyrics cache in `%APPDATA%\pslsvt\`. |
| `KYOAME-v*-windows-x64-portable.exe` | Standalone portable build (statically linked C/C++ runtime). Stores all data beside the EXE in `PSLSVT-SND-Data\`. |
| `SHA256SUMS.txt` | SHA-256 checksums for verifying downloads. |

> **Tip:** Both builds are standalone single executables with embedded fonts and icon. Drop your music folders in or click **«ВЫБРАТЬ ПАПКУ С МУЗЫКОЙ»** on first launch. *(Note: the player UI is currently in Russian, with full Latin, Cyrillic, Japanese, and Korean Hangul rendering for tracks and lyrics.)*

---

## Gallery

<div align="center">

### 20 ARISETSU Themes — 10 Dark CRT & Light Paper Pairs

<img src="docs/media/themes.gif" width="880" alt="Switching between ARISETSU dark and light themes" />

<br />

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/media/home.png" alt="Home page and My Wave" /><br />
      <sub><b>Home &amp; My Wave</b> — mini-deck, telemetry, recent plays, artists &amp; albums</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/media/focus-lyrics.png" alt="Focus Mode with split-stage synced lyrics" /><br />
      <sub><b>Focus Mode + Synced Lyrics</b> — split-stage karaoke with multilingual fonts</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="docs/media/now-playing-light.png" alt="Now Playing in light Paper theme" /><br />
      <sub><b>Now Playing (Light Paper Theme)</b> — live CAVA spectrum &amp; dithering cover art</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/media/settings-themes.png" alt="Full-page Settings and theme gallery" /><br />
      <sub><b>Full-Page Settings</b> — 5 tabs, 20 themes, ambient preview &amp; library tools</sub>
    </td>
  </tr>
</table>

</div>

---

## Key Features

### Real-Time Lock-Free Audio Engine
- Native playback via `cpal` + `symphonia` + `rubato` with **zero allocations and zero locks** inside the audio callback (verified in debug tests with `assert_no_alloc`).
- Supported formats: **MP3, FLAC, Ogg Vorbis, Ogg Opus** (mono & stereo), **WAV, AAC/M4A, ALAC**.
- **10-band peaking EQ** in `f64` with one-pole parameter smoothing and impulse-response preamp headroom.
- **EBU R128 loudness normalization** (`ebur128`) computed in a background thread, plus ReplayGain tag preference.
- **Live output device switching**, automatic recovery on device disconnect, `v²` volume curve, and **CAVA-inspired dual-window FFT spectrum** (`Bars`, `Glyphs`, `Step`) + stereo L/R VU meters.
- Gapless playback for MP3, FLAC, Ogg Vorbis, and WAV *(AAC/M4A may have a micro-gap due to upstream symphonia behavior)*.

### Home & Universal Local «My Wave»
- Full-width **Home** landing page with a live mini-deck, clickable library telemetry, recent tracks, top artists, albums, playlists, and recently added releases.
- Autonomous local **«My Wave»** recommendation engine that works out of the box on *any* music folder:
  - **12D acoustic DNA analysis** (`symphonia` + `realfft`): energy, dynamics, brightness, rolloff, flatness, ZCR, 4 frequency bands, tempo, and pulse.
  - Optional read-only integration with `<folder>/metadata.db` (weighted tags, similar artists & tracks).
  - Mood filters with word-boundary & anti-tag guards, loudness fallback, freshness control, endless 30-track refill, Wave by Track / Artist, and instant adaptation to skips or dislikes (`X`).

### Synced Lyrics & Full Multilingual Typography
- Cascade lookup: local `.lrc` sidecar → embedded tag (`lofty`) → **[LRCLIB](https://lrclib.net/)** (synced, plain, and instrumental flags) → **VocaDB / UtaiteDB / TouhouDB** (Original, Romanized, and Translation).
- Cached locally in `library.db` v3 (`lyrics` table) with an optional batch downloader and `.lrc` file export in **Settings → Library**.
- **Focus Mode split-stage** (Apple Music / Pear Desktop style) & **Now Playing tab** (Spotify style), smooth auto-scroll with manual wheel pause, **click-to-seek**, manual sync offset (`±0.2s`), animated intro/interlude dots, and variant switcher.
- All fonts are **bundled inside the binary** (no system font fallback): `Cozette` (MIT), `Silkscreen` (OFL), `DotGothic16` (OFL), `IBM Plex Mono` (OFL), and **`NeoDunggeunmo`** v1.601 (OFL) for complete **Korean Hangul** support alongside Latin, Cyrillic, and Japanese (kana & kanji).

### ARISETSU Visual System & Desktop Polish
- **20 themes** (10 dark CRT / light Paper pairs) with instant polarity switching (`− / = / [` or top-bar toggle).
- **10 animated active background styles** with a dedicated **live preview viewport** inside Settings, plus reworked CRT/film grain, scanlines, vignette, text phosphor glow, and transition glitches.
- **Bayer 4×4 / 8×8 cover dithering** (or raw PNG/JPEG covers) and procedural 1-bit glyph covers for untagged tracks.
- Optional **frameless custom titlebar** (off by default) with drag area, 8-way resize, and vector window controls.
- Unified `ease_out_cubic` **UI animations** (toggleable) and an optional always-on-top **Windows taskbar mini-widget**.

### Built-In Library Maintenance
- Virtualized track table built to scroll smoothly across 10,000+ tracks, M3U/M3U8 import & export, editable drag-and-drop queue, `SHUF` / `REP`, and folder watching via `notify`.
- **Metadata & cover enricher** (Deezer, iTunes, VocaDB, MusicBrainz + Cover Art Archive, optional in-memory Discogs token) that fills only missing genre, year, and 600×600 JPEG covers.
- **Duplicate finder & reversible quarantine** protecting distinct versions (`live`, `piano`, `instrumental`, `remix`, `slowed`, `cover`), updating playlist paths, and offering 1-click restore.

---

## Keyboard Shortcuts

| Keys | Action |
|---|---|
| `Space` | Play / Pause |
| `Left` / `Right` | Seek −5s / +5s |
| `Shift + Left` / `Right` | Previous / Next track |
| `Up` / `Down` | Volume +5% / −5% |
| `M` | Mute / Unmute |
| `L` | Toggle Favorite |
| `X` | Dislike / Skip in Wave |
| `N` | Toggle «Now Playing» |
| `T` | Toggle Synced Lyrics |
| `F11` | Toggle Focus Mode |
| `Ctrl + F` or `/` | Search library |
| `Enter` | Play selected track |
| `1–9`, `0` | Select ARISETSU theme pair |
| `−` / `=` / `[` | Toggle dark / light polarity |
| `Esc` | Close settings / dialog / search |

---

## Building from Source

### Windows (x64)
Requires **Rust stable (1.95+)**, **Visual Studio Build Tools (C++ workload + Windows SDK)**, and **CMake** (for building bundled `libopus`).

```powershell
# Run directly in release mode
cargo run --locked --release

# Build standalone desktop EXE -> target/desktop/KYOAME.exe
.\tools\build-desktop.ps1

# Build standalone portable EXE (static CRT) -> target/portable/KYOAME-Portable.exe
.\tools\build-desktop.ps1 -Portable
```

### Linux (Arch)
```bash
sudo pacman -S rustup base-devel alsa-lib cmake
rustup default stable
cargo run --locked --release
```

### Verification & CLI Diagnostics
```powershell
cargo clippy --locked --all-targets -- -D warnings
cargo clippy --locked --all-targets --features portable -- -D warnings
cargo test --locked -- --test-threads=1
```

| Command | Purpose |
|---|---|
| `cargo run --release -- --play FILE` | Console player (`help` lists commands) |
| `cargo run --release -- --render IN OUT.wav --rate 48000 --seek 5.125` | Offline decode & resample to WAV |
| `cargo run --release -- --audio-check FILE` | Decode/resample diagnostic report |
| `cargo run --release -- --scan /path/to/music` | Offline folder compatibility scan |
| `cargo run --release -- --font-report` | Bundled font coverage report |
| `cargo run --release -- --eq-report` | Offline EQ frequency-response check |

---

## Roadmap

- [x] **Stages 0–9 (Core SPEC)** — Real-time audio engine, EQ, spectrum, library, queue, covers, CRT effects
- [x] **v1.3.6 Stages 1–5** — KYŌAME rebrand, ARISETSU 20 themes, full-page Settings, Home, reworked Focus Mode, optional custom titlebar, local 12D «My Wave», built-in enricher, reversible duplicate quarantine, UI animations
- [x] **Lyrics & Korean Hangul** — LRCLIB + VocaDB/UtaiteDB/TouhouDB downloader, `library.db` v3 cache, karaoke viewer (`T`), `NeoDunggeunmo`
- [ ] **Stage 6 — «On Air»** — Internet radio (Radio Browser API, custom URLs/M3U, ICY metadata)
- [ ] **Stage 7 / SPEC Stage 10** — Remote providers (Navidrome / OpenSubsonic / Jellyfin)

---

## Documentation & Design References

- [Russian README / Русская документация](README.ru.md)
- [Architecture & Specification (`SPEC.md`)](SPEC.md) · [Roadmap (`PLAN.md`)](PLAN.md) · [Changelog (`evollog.md`)](evollog.md)
- [ARISETSU Design System (`reference/ARISETSU-G.html`)](reference/ARISETSU-G.html)
- [Font Sources & Licenses (`assets/fonts/SOURCES.md`)](assets/fonts/SOURCES.md)
- [Contributor Guide (`AGENTS.md`)](AGENTS.md)

<div align="center">
<sub>Bundled fonts are licensed under MIT (Cozette) and SIL Open Font License 1.1 (DotGothic16, IBM Plex Mono, Silkscreen, NeoDunggeunmo).</sub>
</div>
