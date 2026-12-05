"""Build the bundled Other icon font and catalog from an extracted Simple Icons npm package."""

import argparse
import json
from pathlib import Path
from xml.etree import ElementTree

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.t2CharStringPen import T2CharStringPen
from fontTools.pens.transformPen import TransformPen
from fontTools.svgLib.path import parse_path


VERSION = "16.39.0"
GROUPS = {
    "Programs": """
        figma blender krita sketch davinciresolve obsstudio audacity kdenlive freecad
        autodesk unity unrealengine libreoffice onlyoffice googledocs vim intellijidea
        pycharm webstorm androidstudio xcode cursor warp iterm2 ghostty docker github
        gitlab bitbucket firefox googlechrome safari brave opera torbrowser apple linux
        ubuntu archlinux linuxmint raspberrypi python typescript react nodedotjs
        jupyter goland clion rider rubymine datagrip eclipseide gradle cmake wezterm
        podman kubernetes vagrant opensuse openssl
    """,
    "Apps": """
        notion obsidian logseq joplin evernote googledrive dropbox box icloud gmail
        protonmail thunderbird googlecalendar googlekeep googlemaps googlephotos
        googlesheets googleslides googletranslate todoist ticktick trello asana clickup
        airtable linear jira confluence basecamp zoom googlemeet toggl calendly miro
        bitwarden 1password keepassxc signal protonvpn wireguard tailscale pocketcasts
        shazam applepodcasts applemusic spotify deezer tidal soundcloud netflix crunchyroll
        plex jellyfin nextcloud syncthing duolingo kahoot udemy coursera khanacademy
        wikipedia claude anthropic perplexity huggingface paypal stripe wise revolut
        shopify airbnb uber
        nextdns proton protondrive protoncalendar notesnook outline anytype
        penpot excalidraw strava garmin fitbit komoot rss duckduckgo startpage
    """,
    "Social": """
        youtube youtubemusic instagram facebook messenger whatsapp telegram discord reddit
        twitch tiktok snapchat pinterest x threads bluesky mastodon tumblr medium substack
        vimeo behance dribbble devdotto stackoverflow hackernoon clubhouse meetup patreon
        kofi buymeacoffee element matrix line wechat vsco pixiv flickr kick
        goodreads diaspora vk odnoklassniki bandcamp mixcloud
        disqus furaffinity lastdotfm betterdiscord teamspeak discourse
    """,
    "Games": """
        steam steamdeck steamdb epicgames gogdotcom itchdotio humblebundle playstation
        playstation2 playstation3 playstation4 playstation5 ea ubisoft rockstargames
        riotgames leagueoflegends valorant dota2 counterstrike fortnite roblox pubg
        squareenix sega gameloft chessdotcom lichess retroarch dolphin lutris
        heroicgameslauncher modrinth curseforge
        atari retropie boardgamegeek osu faceit thunderstore protondb
    """,
}

# Keep saved icons identified by slug. Codepoints are internal to the bundled font.
FONT_NAME = "NoteonOtherIcons"
FONT_WIDTH = 850


def build(package: Path, workspace: Path) -> None:
    package_version = json.loads((package / "package.json").read_text(encoding="utf-8"))["version"]
    if package_version != VERSION:
        raise ValueError(f"Expected Simple Icons {VERSION}, found {package_version}")

    data = json.loads((package / "data/simple-icons.json").read_text(encoding="utf-8"))
    icons = {entry["slug"]: entry for entry in data}
    charstrings = {".notdef": T2CharStringPen(FONT_WIDTH, None).getCharString()}
    cmap = {}
    entries = []
    grouped = {slug: group for group, slugs in GROUPS.items() for slug in slugs.split()}
    candidates = list(grouped) + sorted(icons.keys() - grouped.keys())
    seen_paths = set()
    for slug in candidates:
        entry = icons[slug]
        if entry.get("license", {}).get("type") not in (None, "CC0-1.0"):
            if slug in grouped:
                raise ValueError(f"Review the asset license for {slug}")
            continue

        svg = ElementTree.parse(package / "icons" / f"{slug}.svg")
        paths = tuple(path.attrib["d"] for path in svg.findall(".//{http://www.w3.org/2000/svg}path"))
        if not paths or (slug not in grouped and paths in seen_paths):
            continue
        seen_paths.add(paths)

        pen = T2CharStringPen(FONT_WIDTH, None)
        transform = TransformPen(pen, (32, 0, 0, -32, 41, 765))
        for path in paths:
            parse_path(path, transform)
        charstrings[slug] = pen.getCharString()

        codepoint = 0xF0000 + len(cmap)
        cmap[codepoint] = slug
        title = json.dumps(entry["title"], ensure_ascii=False)
        group = grouped.get(slug, "Brands")
        entries.append(
            f'    brand!("{slug}", {title}, {group}, "\\u{{{codepoint:x}}}", 0x{entry["hex"].lower()}),'
        )

    font = FontBuilder(1000, isTTF=False)
    font.setupGlyphOrder(list(charstrings))
    font.setupCharacterMap(cmap)
    font.setupHorizontalMetrics({name: (FONT_WIDTH, 0) for name in charstrings})
    font.setupHorizontalHeader(ascent=800, descent=-200)
    font.setupNameTable({
        "familyName": "Noteon Other Icons",
        "styleName": "Regular",
        "fullName": "Noteon Other Icons",
        "psName": FONT_NAME,
    })
    font.setupOS2(sTypoAscender=800, sTypoDescender=-200, usWinAscent=800, usWinDescent=200)
    font.setupPost()
    font.setupCFF(FONT_NAME, {"FullName": "Noteon Other Icons", "Weight": "Regular"}, charstrings, {})
    font.font.recalcTimestamp = False
    font.font["head"].created = font.font["head"].modified = 3800000000
    font.save(workspace / "assets/other-icons.otf")

    catalog = workspace / "src/ui/other_icons/brands.rs"
    catalog.parent.mkdir(parents=True, exist_ok=True)
    catalog.write_text(
        f"// Generated from Simple Icons {VERSION} by scripts/generate_other_icons.py.\n"
        + "&[\n"
        + "\n".join(entries)
        + "\n]\n",
        encoding="utf-8",
        newline="\n",
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path, help="Extracted simple-icons npm package directory")
    args = parser.parse_args()
    build(args.package, Path(__file__).resolve().parent.parent)

