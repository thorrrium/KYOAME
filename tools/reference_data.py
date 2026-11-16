"""Extract stage-0 palette and coverage fixtures without modifying the oracle."""
from html import unescape
from html.parser import HTMLParser
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
spec = (ROOT / "SPEC.md").read_text(encoding="utf-8-sig")
source = (ROOT / "reference/music_01.html").read_text(encoding="utf-8-sig")
fields = "bg pan line dim fg hi acc ac2 warn grain scan".split()
rows = []
for line in spec.splitlines():
    cells = [cell.strip() for cell in line.split("|")[1:-1]]
    if len(cells) != 13 or not cells[2].startswith("#"):
        continue
    values = []
    for field, value in zip(fields, cells[2:]):
        if value.startswith("#"):
            rgb = tuple(int(value[i:i + 2], 16) for i in (1, 3, 5))
            values.append(f"{field}: Color32::from_rgb{rgb}")
        else:
            values.append(f"{field}: {float(value)}")
    rows.append('    Palette { name: "' + cells[0] + '", glyph: "' + cells[1] + '", ' + ", ".join(values) + " },")
assert len(rows) == 13
(ROOT / "src/ui/palettes.rs").write_text(
    "// Generated from SPEC.md section 7 by tools/reference_data.py.\n"
    + "pub const PALETTES: [Palette; 13] = [\n" + "\n".join(rows) + "\n];\n",
    encoding="utf-8",
)


class Text(HTMLParser):
    def __init__(self):
        super().__init__()
        self.skip = False
        self.parts = []

    def handle_starttag(self, tag, attrs):
        if tag in ("script", "style"):
            self.skip = True
        self.parts.extend(value for name, value in attrs if name in ("title", "placeholder", "aria-label") and value)

    def handle_endtag(self, tag):
        if tag in ("script", "style"):
            self.skip = False

    def handle_data(self, data):
        if not self.skip and data.strip():
            self.parts.append(data.strip())


parser = Text()
parser.feed(source)
# Include script literals: dynamic labels, kaomoji, toasts and all rain pools.
# This is a deliberate superset; Hangul is reported as excluded from v1.
script = source.split("<script>", 1)[1].split("</script>", 1)[0]
literals = re.findall(r"'([^'\n]*)'|\"([^\"\n]*)\"|`([^`]*)`", script)
parser.parts.extend(unescape(next(value for value in match if value)) for match in literals if any(match))
(ROOT / "assets/reference-strings.txt").write_text("\n".join(part.rstrip() for part in parser.parts) + "\n", encoding="utf-8")
