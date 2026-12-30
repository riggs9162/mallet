"""Build the Mallet site and wiki from the checked-in editor manual and tool definitions."""

import argparse
import html
import json
import re
import shutil
from pathlib import Path

import markdown
from markdown.extensions.toc import slugify

from catalogue import ART, CHAPTERS, SUBHEADS

ROOT = Path(__file__).resolve().parents[2]
SITE = ROOT / "site"
SRC = ROOT / "crates/mallet/src"
DOCS = ROOT / "docs/wiki"
REPO = "https://github.com/riggs9162/mallet"
PAGES = [page for group in CHAPTERS.values() for page in group]
LINKS = {slugify(name, "-"): slug for slug, _, _, *sources in PAGES for name in sources}
LINKS["particles"] = "particles"


def read(path):
    return path.read_text(encoding="utf-8")


def clean(markup):
    return " ".join(html.unescape(re.sub(r"<[^>]*>", " ", markup)).split())


def paragraphs(text):
    return "\n\n".join(re.split(r"(?<=\.) (?=[A-Z][^.\n]{20,}\.)", text)) if len(text) > 800 else text


def source_sections():
    pieces = re.split(r"^#{2,3} (.+)$", read(ROOT / "README.md"), flags=re.M)
    sections = dict(zip(pieces[1::2], (s.strip() for s in pieces[2::2])))

    def extract_tail(section, prefix):
        body, marker, tail = sections[section].partition("\n\n" + prefix)
        if not marker:
            raise ValueError(f"Check the {section} chapter boundary at {prefix!r}")
        sections[section] = body
        return prefix + tail

    views = extract_tail("Controls", "As in Hammer, 3D Textured")
    performance = extract_tail("Particles", "Options > Viewports > Frame rate limit")
    sky = extract_tail("Layout", "Behind everything")
    sections["@environment"] = (
        "## Skyboxes and saved views\n\n" + sky
        + "\n\n## Shading and Net Graph\n\n" + views.replace(
            "\n\nWater looks", "\n\n## Water reflections\n\nWater looks")
        + "\n\n## Frame limits and culling\n\n" + performance
    )
    return sections


def gestures(controls):
    return [tuple(cell.strip() for cell in line.strip("|").split("|"))
            for line in controls.splitlines() if line.startswith("|")][2:]


def command_index():
    source = read(SRC / "keymap.rs")
    actions = source.split("pub enum Action {", 1)[1].split("\n}", 1)[0]
    modifiers = {"key": "", "shift": "Shift+", "ctrl": "Ctrl+", "alt": "Alt+", "ctrl_shift": "Ctrl+Shift+"}
    symbols = {"OpenBracket": "[", "CloseBracket": "]", "Minus": "-", "Plus": "+"}
    chords = {}
    for action, modifier, key in re.findall(r"Action::(\w+), Chord::(\w+)\(Key::(\w+)\)", source):
        chords.setdefault(action, []).append(modifiers[modifier] + symbols.get(key, key))
    rows = []
    for notes, action in re.findall(r"((?:    ///.*\n)*)    (\w+),", actions):
        name = re.sub(r"(?<=[a-z])(?=[A-Z0-9])|(?<=D)(?=[A-Z])", " ", action)
        note = " ".join(notes.replace("///", "").split())
        keys = " / ".join(chords.get(action, [])) or "—"
        rows.append(f"| **{name}**" + (f"<br>{note}" if note else "") + f" | {keys} |")
    return ("## Command index\n\nA dash means no default key is assigned. Some keys depend on the active tool "
            "or viewport. See **Edit → Mallet Options → Keyboard** to look up an action in the editor.\n\n"
            "| Action | Default |\n| --- | --- |\n" + "\n".join(sorted(rows)))


def mcp_reference():
    tools = {}
    for path in [SRC / "tools.rs", *sorted((SRC / "tools").glob("*.rs"))]:
        source = read(path)
        matches = re.findall(r'\btool\(\s*"(\w+)",\s*"((?:[^"\\]|\\[\s\S])*)"', source)
        if len(matches) != len(re.findall(r'\btool\(\s*"', source)):
            raise ValueError(f"Unrecognised MCP definition in {path}")
        for name, description in matches:
            value = re.sub(r"\\\s*\n\s*", "", description)
            tools[name] = html.escape(json.loads('"' + value + '"'))
    if "get_status" not in tools or "batch" not in tools:
        raise ValueError("Missing MCP definitions")
    result = ["## Using the reference\n\n" + f"These {len(tools)} tools are exposed by Mallet’s local MCP server. "
              "Start with [the setup guide](../automation/) and call **get_status** to check the map. "
              "Use your client’s tools/list request for the argument schema of the installed version."]
    for name in sorted(tools):
        result.append(f'## {name}\n\n{tools[name]}')
    return "\n\n".join(result)


def article_source(name, sections, rows):
    if name == "@mcp":
        return mcp_reference()
    if name == "@keys":
        return command_index()
    if name == "Controls":
        return "## Gestures and context shortcuts\n\n" + "\n\n".join(
            f"### {key}\n\n{paragraphs(body)}" for key, body in rows)
    if name == "@environment":
        return sections[name]
    if name.startswith("@"):
        def control(match):
            key = match[1]
            return f"**{key}**\n\n{paragraphs(dict(rows)[key])}"
        return re.sub(r"\{\{(.+?)\}\}", control, read(DOCS / (name[1:] + ".md")))
    body = sections[name]
    if name == "Running":
        build, setup = body.split("\n\nThe 3D view shows", 1)
        return (read(DOCS / "setup.md") + "\n\n## Game folders and Steam libraries\n\nThe 3D view shows"
                + setup.replace("\n\nCompiling uses", "\n\n## Compiler setup\n\nCompiling uses", 1)
                .replace("\n\nProp entities", "\n\n## Loading models\n\nProp entities", 1)
                + "\n\n## Build from source\n\n" + build)
    if name == "Automation":
        body += "\n\n" + read(DOCS / "mcp-setup.md")
    for prefix, heading in SUBHEADS.get(name, {}).items():
        body = body.replace("\n\n" + prefix, f"\n\n## {heading}\n\n{prefix}", 1)
    return f"## {name}\n\n{body}"


def link(match):
    target = match[1]
    if target.startswith("#"):
        return "](../" + LINKS[target[1:]] + "/)"
    if target.startswith(("https://", "../")):
        return match[0]
    return f"]({REPO}/blob/main/{target})"


def render_article(sources, sections, rows):
    source = "\n\n".join(article_source(name, sections, rows) for name in sources)
    source = re.sub(r"\]\(([^)]+)\)", link, source)
    renderer = markdown.Markdown(extensions=["tables", "fenced_code", "sane_lists", "toc"])
    markup = renderer.convert(source)
    if "@keys" in sources:
        markup = re.sub(r"<tr>\n<td><strong>([^<]+)</strong>", lambda m:
                        f'<tr id="key-{slugify(m[1], "-")}">\n<td><strong>{m[1]}</strong>', markup)
    return markup


def walkthroughs():
    """Group illustrated exercises by the published section they accompany."""
    lessons = {}
    chunks = re.split(r"^## ([\w-]+)#([\w-]+)$", read(DOCS / "walkthroughs.md"), flags=re.M)
    for slug, anchor, body in zip(chunks[1::3], chunks[2::3], chunks[3::3]):
        key = (slug, anchor)
        if key in lessons:
            raise ValueError(f"Duplicate exercise at {slug}#{anchor}")
        lessons[key] = markdown.markdown(body.strip(), extensions=["sane_lists", "tables", "toc"])
    return lessons


def figure(match):
    """Use a still poster until the reader asks to load a matching motion WebP."""
    alt, name, caption = match.groups()
    path = SITE / "wiki/media" / f"{name}.webp"
    with path.open("rb") as image:
        header = image.read(25)
    if header[12:16] != b"VP8L":
        raise ValueError(f"Export a lossless still for {name}")
    bits = int.from_bytes(header[21:25], "little")
    width, height = (bits & 16383) + 1, ((bits >> 14) & 16383) + 1
    motion = path.with_name(f"{name}-motion.webp")
    attr = f' data-motion="../media/{motion.name}"' if motion.exists() else ""
    src = f"../media/{path.name}"
    return (f'<figure class="demo"{attr}><a href="{src}">'
            f'<img src="{src}" width="{width}" height="{height}" alt="{alt}" loading="lazy"></a>'
            f'<figcaption>{caption}</figcaption></figure>')


def illustrate(slug, markup, lessons):
    """Place each exercise at the end of its section, including it in search and navigation."""
    def insert(match):
        extra = lessons.pop((slug, match[1]), "")
        return match[0] + "\n" + extra + "\n"

    markup = re.sub(r'<h2 id="([^"]+)">.*?(?=<h2 id="|\Z)', insert, markup, flags=re.S)
    return re.sub(r'<p><img alt="([^"]+)" src="\.\./media/([\w-]+)\.webp" title="([^"]+)" /></p>', figure, markup)


def records(slug, title, summary, markup):
    yield [slug + "/", title, summary]
    parts = re.split(r'<h[23] id="([^"]+)">(.*?)</h[23]>', markup, flags=re.S)
    for anchor, subtitle, text in zip(parts[1::3], parts[2::3], parts[3::3]):
        if anchor == "command-index":
            for ref, row in re.findall(r'<tr id="([^"]+)">(.*?)</tr>', text, flags=re.S):
                yield [f"{slug}/#{ref}", title + " / " + clean(row.split("</strong>")[0]), clean(row)]
            continue
        yield [f"{slug}/#{anchor}", title + " / " + clean(subtitle), clean(text)]


def cover(group):
    image, alt = ART[group]
    return f'<img src="../assets/{image}.webp" alt="{alt}" loading="lazy">'


def catalogue():
    cards = []
    for group, pages in CHAPTERS.items():
        items = "".join(f'<li><a href="{slug}/">{title}</a></li>' for slug, title, *_ in pages)
        cards.append(f'<section>{cover(group)}<h2>{group}</h2><ul>{items}</ul></section>')
    return '<div class="catalogue">' + "\n".join(cards) + "</div>"


def page_links(pos):
    items = []
    for index, direction in [(pos - 1, "Previous"), (pos + 1, "Next")]:
        if 0 <= index < len(PAGES):
            slug, title, *_ = PAGES[index]
            items.append(f'<a href="../{slug}/"><small>{direction}</small>{title}</a>')
    return '<nav class="pager" aria-label="Related chapters">' + "".join(items) + "</nav>"


def contents(body):
    headings = re.findall(r'<h2 id="([^"]+)">(.+?)</h2>', body)
    items = "".join(f'<li><a href="#{ref}">{title}</a></li>' for ref, title in headings)
    return f'<nav class="contents" aria-label="On this page"><p class="eyebrow">On this page</p><ul>{items}</ul></nav>'


def build(out):
    if out.exists() and any(out.iterdir()):
        raise ValueError("Choose an empty output directory")
    shutil.copytree(SITE, out, dirs_exist_ok=True)
    wiki = out / "wiki"
    layout = read(DOCS / "layout.html")
    handles = "".join(f'<span class="handle" data-at="{corner}"></span>' for corner in "nw n ne w e sw s se".split())
    mark = f'<div class="selection" aria-hidden="true">{handles}<img src="../assets/mallet.svg" alt=""></div>'
    quick = ('<nav class="quick" aria-label="Start reading"><a href="first-map/">Your first map</a>'
             '<a href="workshop/">Visual workshop</a><a href="tools/">Tool palette</a><a href="shortcuts/">Shortcuts</a>'
             '<a href="multiplayer/">Multiplayer hosting</a></nav>')
    sections = source_sections()
    rows = gestures(sections["Controls"])
    index = []
    lessons = walkthroughs()
    for pos, (slug, title, summary, *sources) in enumerate(PAGES):
        folder = wiki / slug
        if slug == "multiplayer":
            markup = read(folder / "index.html").split("<article>")[1].split("</article>")[0]
            markup = re.sub(r'<section id="(.*?)">\s*<h2>', r'<section><h2 id="\1">', markup)
        else:
            folder.mkdir()
            markup = illustrate(slug, render_article(sources, sections, rows), lessons)
            group = next(group for group, pages in CHAPTERS.items() if PAGES[pos] in pages)
            photo = ""
            if slug in ART:
                image, caption = ART[slug]
                src = f"../../assets/{image}.webp"
                photo = (f'<figure class="demo"><a href="{src}"><img src="{src}" alt="{caption}"></a>'
                         f'<figcaption>{caption}</figcaption></figure>')
            content = (f'<div class="wrap reading"><aside>{contents(markup)}</aside>'
                       f'<article>{photo}{markup}{page_links(pos)}</article></div>')
            (folder / "index.html").write_text(layout.format(
                title=title, description=summary, path=slug + "/", base="../../", home="../",
                group=group, body=content, mark="", quick=""), encoding="utf-8")
        index.extend(records(slug, title, summary, markup))
    if lessons:
        raise ValueError(f"Missing walkthrough sections: {list(lessons)}")
    (wiki / "index.html").write_text(layout.format(
        title="Mallet Wiki", description="Learn the editor, build your first map and find the tools for your next one.",
        path="", base="../", home="./", group="Editor documentation", body=catalogue(), mark=mark, quick=quick), encoding="utf-8")
    (wiki / "search.json").write_text(json.dumps(index, ensure_ascii=False), encoding="utf-8")
    print(f"Built {len(PAGES)} wiki chapters and {len(index)} searchable entries in {out}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    build(parser.parse_args().output.resolve())
