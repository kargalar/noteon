"""Generate picker catalogs from twemoji-assets 1.4.0, CLDR 47 and Bootstrap Icons 1.13.1."""

import argparse
import json
import re
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.ttLib.tables._c_m_a_p import CmapSubtable


ROOT = Path(__file__).resolve().parent.parent
CATALOGS = ROOT / "src/ui/icons"
VARIATION_SELECTOR = "\ufe0f"
MONOCHROME_LABELS = {
    "alarm": "alarm", "archive": "arşiv", "arrow": "ok", "bag": "çanta",
    "bell": "zil bildirim", "book": "kitap", "bookmark": "yer imi",
    "box": "kutu", "briefcase": "iş çantası", "calendar": "takvim",
    "camera": "kamera", "card": "kart", "cart": "sepet", "chat": "sohbet mesaj",
    "check": "onay", "clipboard": "pano", "clock": "saat", "cloud": "bulut",
    "code": "kod", "compass": "pusula", "credit-card": "kredi kartı", "diagram": "şema",
    "display": "ekran", "download": "indir", "envelope": "zarf e-posta",
    "file": "dosya", "filter": "filtre", "flag": "bayrak", "folder": "klasör",
    "gear": "ayar dişli", "geo": "konum", "globe": "dünya", "graph": "grafik",
    "grid": "ızgara", "hand": "el", "headphones": "kulaklık", "heart": "kalp",
    "house": "ev", "image": "resim görsel", "inbox": "gelen kutusu", "key": "anahtar",
    "lamp": "lamba", "laptop": "bilgisayar", "lightbulb": "ampul fikir",
    "link": "bağlantı", "list": "liste", "lock": "kilit", "map": "harita",
    "mic": "mikrofon", "music": "müzik", "palette": "palet", "paperclip": "ataş",
    "pen": "kalem", "pencil": "kalem", "person": "kişi", "phone": "telefon",
    "pin": "raptiye", "play": "oynat", "printer": "yazıcı", "search": "arama büyüteç",
    "shield": "kalkan", "star": "yıldız", "sun": "güneş", "table": "tablo",
    "tag": "etiket", "terminal": "terminal", "trash": "çöp kutusu", "trophy": "kupa",
    "truck": "kamyon", "upload": "yükle", "wallet": "cüzdan", "wifi": "kablosuz ağ",
}
MONOCHROME_EXTRAS = """
    activity airplane app award bank basket battery
    bicycle binoculars bluetooth boombox border bounding-box broadcast brush
    building bus-front cake calculator cassette cc-circle circle circle-half coin collection
    columns command controller cpu cup-hot cursor database device-hdd diamond dice-5 disc
    door-open droplet earbuds easel egg eject eraser ethernet exclamation-circle
    eye eyeglasses fast-forward film fingerprint fire floppy
    fuel-pump funnel gem gift globe2 grip-horizontal
    hammer handbag hash hourglass info-circle journal journal-bookmark journal-check
    journal-code journal-medical journal-text joystick kanban keyboard layers life-preserver
    lightning magic magnet megaphone memory menu-button moon mouse newspaper node-plus
    nut octagon paint-bucket patch-check pause peace pentagon
    pie-chart piggy-bank plugin plus-square power puzzle qr-code question-circle quote
    receipt recycle repeat rocket router save scissors screwdriver sd-card server
    shuffle signpost skip-start snow speaker speedometer square sticky stop stopwatch
    suitcase sunglasses symmetry-horizontal tablet telephone text-paragraph thermometer
    ticket toggle-on tools train-front translate tree triangle tv umbrella unlock vector-pen
    virus volume-up watch webcam window wrench x-circle zoom-in zoom-out
""".split()


def read_json(path: Path) -> dict:
    return json.loads(path.read_text(encoding="utf-8"))


def rust_string(value: str) -> str:
    return json.dumps(value, ensure_ascii=False)


def write_catalog(path: Path, heading: str, rows: list[str]) -> None:
    path.write_text(f"// {heading}\n&[\n" + "\n".join(rows) + "\n]\n", encoding="utf-8", newline="\n")


def generate_color(twemoji: Path, cldr: Path, derived: Path) -> None:
    def annotations(language: str) -> dict[str, str]:
        entries = {}
        for package, section in [(cldr, "annotations"), (derived, "annotationsDerived")]:
            data = read_json(package / section / language / "annotations.json")
            for emoji, labels in data[section]["annotations"].items():
                if labels.get("tts"):
                    entries[emoji.replace(VARIATION_SELECTOR, "")] = labels["tts"][0]
        return entries

    base = (CATALOGS / "color_base.rs").read_text(encoding="utf-8")
    legacy = [line for line in base.splitlines() if line.startswith("    (")]
    other = (ROOT / "src/ui/other_icons.rs").read_text(encoding="utf-8").split("const SYMBOLS:")[1].split("];", 1)[0]
    seen = {emoji.replace(VARIATION_SELECTOR, "") for emoji in re.findall(r', "([^"\n]+)"\),', base + other)}
    english = annotations("en")
    turkish = annotations("tr")
    rows = []
    for asset in sorted(twemoji.glob("*.svg")):
        emoji = "".join(chr(int(code, 16)) for code in asset.stem.split("-"))
        key = emoji.replace(VARIATION_SELECTOR, "")
        if key in seen or key not in english or any("🏻" <= char <= "🏿" for char in emoji):
            continue
        seen.add(key)
        label = " · ".join(dict.fromkeys((turkish.get(key, english[key]), english[key])))
        rows.append(f"    ({rust_string(label)}, {rust_string(emoji)}),")
    write_catalog(CATALOGS / "color.rs", "Generated from color_base.rs, Twemoji SVGs and CLDR 47 annotations.", legacy + rows)


def generate_monochrome(bootstrap: Path) -> None:
    codes = read_json(bootstrap / "font/bootstrap-icons.json")
    font = TTFont(bootstrap / "font/fonts/bootstrap-icons.woff", recalcTimestamp=False)
    cmap = font.getBestCmap()
    rows = []
    glyphs = {}
    roots = sorted(MONOCHROME_LABELS, key=len, reverse=True)
    for slug, source_code in sorted(codes.items()):
        root = next((root for root in roots if slug == root or slug.startswith(root + "-")), None)
        if slug.endswith("-fill") or (root is None and slug not in MONOCHROME_EXTRAS):
            continue
        codepoint = 0x100000 + source_code - 0xF000
        glyphs[codepoint] = cmap[source_code]
        english = slug.replace("-", " ")
        label = f"{MONOCHROME_LABELS[root]} · {english}" if root else english
        rows.append(f'    ({rust_string(label)}, "mono:{slug}", "\\u{{{codepoint:x}}}"),')

    options = subset.Options()
    options.name_IDs = [0, 1, 2, 4, 6, 13, 14]
    subsetter = subset.Subsetter(options=options)
    subsetter.populate(glyphs=glyphs.values())
    subsetter.subset(font)
    private_cmap = CmapSubtable.newSubtable(12)
    private_cmap.platformID, private_cmap.platEncID, private_cmap.language = 3, 10, 0
    private_cmap.cmap = glyphs
    font["cmap"].tables = [private_cmap]
    font.flavor = None
    font.save(ROOT / "assets/monochrome-icons.ttf")
    write_catalog(CATALOGS / "monochrome.rs", "Generated from Bootstrap Icons 1.13.1.", rows)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("twemoji", type=Path, help="twemoji-assets/assets/svg directory")
    parser.add_argument("cldr", type=Path, help="Extracted cldr-annotations-full npm package")
    parser.add_argument("derived", type=Path, help="Extracted cldr-annotations-derived-full npm package")
    parser.add_argument("bootstrap", type=Path, help="Extracted bootstrap-icons npm package")
    args = parser.parse_args()
    CATALOGS.mkdir(parents=True, exist_ok=True)
    generate_color(args.twemoji, args.cldr, args.derived)
    generate_monochrome(args.bootstrap)
