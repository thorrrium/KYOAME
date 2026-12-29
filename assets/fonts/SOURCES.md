# Bundled fonts

Downloaded from the official Google Fonts repository on 2026-11-17:

- https://raw.githubusercontent.com/google/fonts/main/ofl/dotgothic16/DotGothic16-Regular.ttf
- https://raw.githubusercontent.com/google/fonts/main/ofl/silkscreen/Silkscreen-Regular.ttf
- https://raw.githubusercontent.com/google/fonts/main/ofl/ibmplexmono/IBMPlexMono-Regular.ttf
- https://github.com/the-moonwitch/Cozette/releases/latest/download/CozetteVector.ttf (MIT license: `Cozette-MIT.txt`, added on 2026-12-27)
- https://github.com/neodgm/neodgm/releases/download/v1.601/neodgm.ttf (NeoDunggeunmo v1.601, SIL OFL 1.1: `NeoDunggeunmo-OFL.txt`, Korean Hangul fallback, added on 2026-12-29)

Each font's accompanying license file (`*-OFL.txt` / `Cozette-MIT.txt`) is preserved beside the font, with a family prefix.
Fonts are embedded with include_bytes!; no runtime download or system font fallback.
